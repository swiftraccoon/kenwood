//! Saves the complete memory of the radio in a new file that only you can read.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example config_backup -- \
//!   --port /dev/cu.usbmodem101 \
//!   --output /absolute/private/directory/thd75-backup.bin
//! ```
//!
//! It changes nothing in the radio, but the radio enters programming mode,
//! shows `PROG MCP` and then restarts its USB connection. The file holds
//! callsigns, positions and messages.
//!
//! You need:
//!
//! - macOS or Linux, the radio on USB, radio type `K,2`, firmware `1.03` or
//!   `1.03.AZM`;
//! - in the radio: automatic reports off, TNC off, manual beacon, VOX off, and
//!   received audio on the USB audio output. The program checks this;
//! - a directory of your own with mode 0700, given by its real path without a
//!   symbolic link. If it is in a git worktree, git must ignore it. The file
//!   must not exist yet.
//!
//! The program asks twice: first whether a list of other conditions is met,
//! such as TX Inhibit and low power, then whether to read from this port into
//! this file. Each time you type the phrase that it prints.
//! `--machine-checked-read-only` leaves the first question out and accepts
//! every beacon method.
//!
//! After the read the program connects again and compares the identity and the
//! settings. Then it writes the file, reads it back and compares every byte.
//!
//! Ctrl-C ends the read after the page. The radio then leaves programming mode
//! by itself, and no file is saved.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use std::error::Error as StdError;
use std::fs::File;
use std::io::{self, IsTerminal, Read, Seek, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use cli_console::signals::EndSignals;
use cli_console::{Signal, aeprintln};
use durable_file::{Access, Writer};
use kenwood_thd75::protocol::{Codec, programming};
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::{MemoryImage, Radio};
use kenwood_transport::Transport;

mod common;
use common::until_signal;

type BackupError = Box<dyn StdError + Send + Sync>;
type BackupResult<T> = Result<T, BackupError>;

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
const DRAIN_QUIET_WINDOW: Duration = Duration::from_millis(30);
const DRAIN_TOTAL_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_UNSOLICITED_BYTES: usize = 64 * 1024;
const OPERATOR_ASSERTIONS: &[&str] = &[
    "packet/TNC mode is Off",
    "APRS Beacon TX Method is Manual",
    "VOX is Off",
    "TX Inhibit is On",
    "scanning is stopped",
    "the lowest RF power is selected",
    "APRS MyCallsign was inspected and corrected if needed",
    "the intended antenna path is selected",
    "headphones and amplified speakers are disconnected",
    "the TUI, REPL, and every other process that could own or use the port are closed",
];
const CAT_SAFETY_SCOPE: &str = "The program checks automatic reports, TNC mode, beacon method, \
    VOX and the USB audio output. It cannot check TX Inhibit, scanning, RF power, the callsign, \
    the antenna or connected audio devices.";

const ID_COMMANDS: &[&[u8]] = &[b"ID\r", b"FV\r", b"TY\r"];
const CAT_SAFETY_COMMANDS: &[&[u8]] = &[b"AI\r", b"TN\r", b"PT\r", b"VX\r", b"IO\r"];

#[derive(Debug, PartialEq, Eq)]
struct Config {
    port: String,
    output: PathBuf,
    machine_checked_read_only: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct RawIdentity {
    id: Vec<u8>,
    firmware: Vec<u8>,
    radio_type: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CatSafetySubset {
    auto_info: Vec<u8>,
    tnc: Vec<u8>,
    beacon: Vec<u8>,
    vox: Vec<u8>,
    io_port: Vec<u8>,
}

#[derive(Debug)]
struct OutputTarget {
    parent: PathBuf,
    final_path: PathBuf,
    directory: File,
}

#[derive(Debug)]
struct StagedOutput {
    target: OutputTarget,
    writer: Writer,
}

impl OutputTarget {
    fn prepare(final_path: &Path) -> BackupResult<Self> {
        if !final_path.is_absolute() {
            return Err(invalid_input("the backup output path must be absolute"));
        }
        let _file_name = final_path
            .file_name()
            .ok_or_else(|| invalid_input("the backup output path needs a file name"))?;
        let requested_parent = output_parent(final_path)?;
        let parent = requested_parent.canonicalize().map_err(|error| {
            invalid_input(format!(
                "the backup parent must already exist as a 0700 directory: {error}"
            ))
        })?;
        if requested_parent != parent {
            return Err(invalid_input(
                "the backup parent path must already be canonical and contain no symlink, '.' or \
                 '..' components",
            ));
        }
        reject_symlinked_ancestors(&parent)?;
        ensure_private_parent(&parent)?;
        validate_git_privacy(&parent)?;

        let directory = File::open(&parent)?;
        let target = Self {
            parent,
            final_path: final_path.to_path_buf(),
            directory,
        };
        target.ensure_unchanged()?;
        Ok(target)
    }

    fn ensure_unchanged(&self) -> BackupResult<()> {
        reject_symlinked_ancestors(&self.parent)?;
        let current_parent = self.parent.canonicalize()?;
        if current_parent != self.parent {
            return Err(invalid_input(
                "the backup parent path changed or became an alias",
            ));
        }
        let path_metadata = std::fs::symlink_metadata(&self.parent)?;
        let handle_metadata = self.directory.metadata()?;
        validate_private_parent_metadata(&self.parent, &path_metadata)?;
        if !same_file(&path_metadata, &handle_metadata) {
            return Err(invalid_input(
                "the backup parent directory changed after validation",
            ));
        }
        Ok(())
    }

    fn stage(self) -> BackupResult<StagedOutput> {
        self.ensure_unchanged()?;
        let writer = Writer::create_new(&self.final_path, Access::Private)?;
        #[cfg(unix)]
        if writer.file().metadata()?.uid() != self.directory.metadata()?.uid() {
            return Err(invalid_input(
                "the backup parent directory must belong to the user who makes the backup",
            ));
        }
        self.ensure_unchanged()?;
        Ok(StagedOutput {
            target: self,
            writer,
        })
    }
}

impl StagedOutput {
    /// Writes the backup and returns its path.
    fn publish(mut self, image: &[u8]) -> BackupResult<PathBuf> {
        self.writer.write_all(image)?;
        let mut staged = self.writer.file();
        staged.rewind()?;
        verify_readback(staged, image)?;

        self.target.ensure_unchanged()?;
        self.writer.finish()?;
        self.target.ensure_unchanged()?;
        verify_readback(&File::open(&self.target.final_path)?, image)?;
        Ok(self.target.final_path)
    }
}

/// Reads the backup file from its current position to its end and compares it
/// with the image.
fn verify_readback(mut file: &File, image: &[u8]) -> BackupResult<()> {
    let mut readback = Vec::with_capacity(image.len());
    let length = file.read_to_end(&mut readback)?;
    if readback != image {
        return Err(invalid_input(format!(
            "the backup file holds {length} bytes that are not the {} bytes of the radio",
            image.len()
        )));
    }
    Ok(())
}

#[tokio::main]
async fn main() -> BackupResult<()> {
    let config = parse_args()?;
    validate_usb_port(&config.port)?;
    let staged_output = OutputTarget::prepare(&config.output)?.stage()?;
    if config.machine_checked_read_only {
        println!("Leaving out the list of conditions. The beacon method can be any.");
        println!("{CAT_SAFETY_SCOPE}");
    } else {
        confirm_ui_checked(&config.port)?;
    }

    let mut transport = SerialTransport::open(&config.port)?;
    let mut codec = Codec::new();
    let preflight_result = run_preflight(&mut transport, &mut codec).await;
    let (identity, cat_safety) = match preflight_result {
        Ok(preflight) => preflight,
        Err(error) => return Err(with_close_result(error, transport.close().await)),
    };

    if let Err(error) = validate_expected_identity(&identity)
        .and_then(|()| validate_cat_safety_subset(&cat_safety, config.machine_checked_read_only))
    {
        return Err(with_close_result(error, transport.close().await));
    }

    if let Err(error) = confirm_backup(&config) {
        return Err(with_close_result(error, transport.close().await));
    }

    let confirmation_preflight = run_preflight(&mut transport, &mut codec).await;
    let (confirmed_identity, confirmed_cat_safety) = match confirmation_preflight {
        Ok(preflight) => preflight,
        Err(error) => return Err(with_close_result(error, transport.close().await)),
    };
    if let Err(error) = validate_expected_identity(&confirmed_identity).and_then(|()| {
        validate_cat_safety_subset(&confirmed_cat_safety, config.machine_checked_read_only)
    }) {
        return Err(with_close_result(error, transport.close().await));
    }
    if confirmed_identity != identity || confirmed_cat_safety != cat_safety {
        return Err(with_close_result(
            invalid_input(
                "the radio or one of its five settings changed during the question; its memory \
                 was not read",
            ),
            transport.close().await,
        ));
    }

    let mut radio = Radio::new(transport);
    let mut signals = EndSignals::with_hangup()?;

    println!(
        "Reading all {} bytes at 9600 baud...",
        programming::TOTAL_SIZE
    );
    let image = match read_image(&mut radio, signals.recv()).await {
        Ok(image) => image,
        Err(error) => return Err(with_close_result(error, radio.disconnect().await)),
    };

    let postflight: BackupResult<PathBuf> = tokio::select! {
        biased;
        signal = signals.recv() => Err(invalid_input(format!(
            "the program was stopped after it had read the memory (signal {signal}); no backup \
             was saved"
        ))),
        result = async {
            radio.disconnect().await?;

            validate_usb_port(&config.port)?;
            let mut post_transport = SerialTransport::open(&config.port)?;
            let mut post_codec = Codec::new();
            let post_result = run_preflight(&mut post_transport, &mut post_codec).await;
            let post_close = post_transport.close().await;
            let (post_identity, post_cat_safety) = match post_result {
                Ok(preflight) => {
                    post_close?;
                    preflight
                }
                Err(error) => return Err(with_close_result(error, post_close)),
            };

            validate_expected_identity(&post_identity)?;
            validate_cat_safety_subset(&post_cat_safety, config.machine_checked_read_only)?;
            if post_identity != identity || post_cat_safety != cat_safety {
                return Err(invalid_input(
                    "post-operation raw identity or CAT safety bytes differ from preflight; backup \
                     bytes were not written",
                ));
            }

            staged_output.publish(&image)
        } => result,
    };

    let saved = postflight?;
    println!("Saved {} bytes to {}.", image.len(), saved.display());
    println!("The identity and the settings of the radio are the same as before.");
    Ok(())
}

fn parse_args() -> BackupResult<Config> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from<I>(args: I) -> BackupResult<Config>
where
    I: IntoIterator<Item = String>,
{
    let mut port = None;
    let mut output = None;
    let mut machine_checked_read_only = false;
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--machine-checked-read-only" if !machine_checked_read_only => {
                machine_checked_read_only = true;
            }
            "--port" if port.is_none() => {
                port = Some(
                    args.next()
                        .ok_or_else(|| invalid_input(format!("missing value for {flag}")))?,
                );
            }
            "--output" if output.is_none() => {
                output =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        invalid_input(format!("missing value for {flag}"))
                    })?));
            }
            "--machine-checked-read-only" | "--port" | "--output" => {
                return Err(invalid_input(format!("duplicate argument: {flag}")));
            }
            _ => return Err(invalid_input(format!("unknown argument: {flag}"))),
        }
    }

    let port = port.ok_or_else(|| invalid_input(usage()))?;
    let output = output.ok_or_else(|| invalid_input(usage()))?;
    Ok(Config {
        port,
        output,
        machine_checked_read_only,
    })
}

const fn usage() -> &'static str {
    "usage: config_backup --port /dev/cu.usbmodemNNN --output /absolute/private/backup.bin \
     [--machine-checked-read-only]"
}

fn validate_usb_port(port: &str) -> BackupResult<()> {
    if !Path::new(port).is_absolute() || SerialTransport::is_bluetooth_port(port) {
        return Err(invalid_input(
            "the port must be an absolute USB CDC path, not Bluetooth",
        ));
    }
    let matches = SerialTransport::discover_usb()?
        .into_iter()
        .filter(|candidate| candidate.port_name == port)
        .count();
    if matches == 1 {
        Ok(())
    } else {
        Err(invalid_input(format!(
            "the exact port must enumerate once as USB VID:PID 2166:9023: {port}"
        )))
    }
}

fn output_parent(path: &Path) -> BackupResult<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| invalid_input("the backup output path needs a parent directory"))
}

fn reject_symlinked_ancestors(path: &Path) -> BackupResult<()> {
    for ancestor in path.ancestors() {
        let metadata = std::fs::symlink_metadata(ancestor)?;
        if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
            return Err(invalid_input(format!(
                "every backup parent ancestor must be a real directory, not a symlink: {}",
                ancestor.display()
            )));
        }
    }
    Ok(())
}

fn validate_git_privacy(directory: &Path) -> BackupResult<()> {
    let discovery = Command::new("git")
        .arg("-C")
        .arg(directory)
        .arg("rev-parse")
        .arg("--show-toplevel")
        .output()?;
    if !discovery.status.success() {
        return Ok(());
    }
    let worktree_text = std::str::from_utf8(&discovery.stdout)?.trim();
    let worktree = Path::new(worktree_text).canonicalize()?;
    if !directory.starts_with(&worktree) {
        return Err(invalid_input(
            "git reported a worktree that does not contain the backup directory",
        ));
    }
    let ignored = Command::new("git")
        .arg("-C")
        .arg(&worktree)
        .arg("check-ignore")
        .arg("--quiet")
        .arg("--")
        .arg(directory)
        .status()?;
    if ignored.success() {
        Ok(())
    } else {
        Err(invalid_input(
            "an in-worktree backup directory must be covered by .gitignore",
        ))
    }
}

#[cfg(unix)]
fn ensure_private_parent(parent: &Path) -> BackupResult<()> {
    let metadata = std::fs::symlink_metadata(parent)?;
    validate_private_parent_metadata(parent, &metadata)
}

#[cfg(unix)]
fn validate_private_parent_metadata(
    parent: &Path,
    metadata: &std::fs::Metadata,
) -> BackupResult<()> {
    if !metadata.file_type().is_dir()
        || metadata.file_type().is_symlink()
        || metadata.mode() & 0o777 != 0o700
    {
        return Err(invalid_input(format!(
            "backup parent must be a real directory with mode 0700: {}",
            parent.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_private_parent(_parent: &Path) -> BackupResult<()> {
    Err(invalid_input(
        "this guarded backup requires Unix file modes for a 0700 parent and 0600 output",
    ))
}

#[cfg(not(unix))]
fn validate_private_parent_metadata(
    _parent: &Path,
    _metadata: &std::fs::Metadata,
) -> BackupResult<()> {
    Err(invalid_input(
        "this guarded backup requires Unix directory identity and mode checks",
    ))
}

#[cfg(unix)]
fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
const fn same_file(_left: &std::fs::Metadata, _right: &std::fs::Metadata) -> bool {
    false
}

fn confirm_ui_checked(port: &str) -> BackupResult<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(invalid_input(
            "the radio UI checklist attestation requires terminal stdin and stdout",
        ));
    }
    let expected = format!("RADIO UI CHECKED {port}");
    println!("Check on the radio that all of these are true:");
    for assertion in OPERATOR_ASSERTIONS {
        println!("  - {assertion}");
    }
    println!("{CAT_SAFETY_SCOPE}");
    println!("Type this phrase, then press Enter:");
    println!("{expected}");
    print!("> ");
    io::stdout().flush()?;

    let mut entered = String::new();
    if io::stdin().read_line(&mut entered)? == 0 {
        return Err(invalid_input(
            "UI attestation input ended before a phrase was read",
        ));
    }
    if strip_line_ending(&entered) != expected {
        return Err(invalid_input(
            "UI checklist attestation did not match; no port was opened",
        ));
    }
    Ok(())
}

fn confirmation_phrase(config: &Config) -> String {
    format!(
        "BACK UP TH-D75 ON {} TO {}",
        config.port,
        config.output.display()
    )
}

fn confirm_backup(config: &Config) -> BackupResult<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(invalid_input(
            "interactive confirmation requires terminal stdin and stdout",
        ));
    }

    let expected = confirmation_phrase(config);
    println!("The five settings are as required.");
    println!("{CAT_SAFETY_SCOPE}");
    println!("The radio now enters programming mode. Nothing is written to it.");
    println!("Type this phrase, then press Enter:");
    println!("{expected}");
    print!("> ");
    io::stdout().flush()?;

    let mut entered = String::new();
    if io::stdin().read_line(&mut entered)? == 0 {
        return Err(invalid_input(
            "confirmation input ended before a phrase was read",
        ));
    }
    let entered = strip_line_ending(&entered);
    if entered != expected {
        return Err(invalid_input(
            "this is not the phrase; the memory of the radio was not read",
        ));
    }
    Ok(())
}

fn strip_line_ending(value: &str) -> &str {
    let value = value.strip_suffix('\n').unwrap_or(value);
    value.strip_suffix('\r').unwrap_or(value)
}

async fn run_preflight<T: Transport>(
    transport: &mut T,
    codec: &mut Codec,
) -> BackupResult<(RawIdentity, CatSafetySubset)> {
    println!("Reading the identity and five settings of the radio...");
    let identity = read_raw_identity(transport, codec).await?;
    validate_expected_identity(&identity)?;
    let cat_safety = read_cat_safety_subset(transport, codec).await?;
    Ok((identity, cat_safety))
}

async fn read_raw_identity<T: Transport>(
    transport: &mut T,
    codec: &mut Codec,
) -> BackupResult<RawIdentity> {
    let responses = query_commands(transport, codec, ID_COMMANDS).await?;
    let [id, firmware, radio_type] = responses
        .try_into()
        .map_err(|_| invalid_input("identity command count changed unexpectedly"))?;
    Ok(RawIdentity {
        id,
        firmware,
        radio_type,
    })
}

async fn read_cat_safety_subset<T: Transport>(
    transport: &mut T,
    codec: &mut Codec,
) -> BackupResult<CatSafetySubset> {
    let responses = query_commands(transport, codec, CAT_SAFETY_COMMANDS).await?;
    let [auto_info, tnc, beacon, vox, io_port] = responses
        .try_into()
        .map_err(|_| invalid_input("CAT safety command count changed unexpectedly"))?;
    Ok(CatSafetySubset {
        auto_info,
        tnc,
        beacon,
        vox,
        io_port,
    })
}

async fn query_commands<T: Transport>(
    transport: &mut T,
    codec: &mut Codec,
    commands: &[&[u8]],
) -> BackupResult<Vec<Vec<u8>>> {
    let mut responses = Vec::with_capacity(commands.len());
    for command in commands {
        responses.push(query_raw(transport, codec, command).await?);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(responses)
}

async fn query_raw<T: Transport>(
    transport: &mut T,
    codec: &mut Codec,
    command: &[u8],
) -> BackupResult<Vec<u8>> {
    drain_stale(transport, codec).await?;
    let mnemonic = command
        .get(..2)
        .ok_or_else(|| invalid_input("raw CAT command is shorter than its mnemonic"))?;
    if command.get(2) != Some(&b'\r') {
        return Err(invalid_input("raw CAT preflight accepts only bare reads"));
    }

    tokio::time::timeout(RESPONSE_TIMEOUT, transport.write(command))
        .await
        .map_err(|_| invalid_input("raw CAT write timed out"))??;

    tokio::time::timeout(RESPONSE_TIMEOUT, async {
        let mut buffer = [0_u8; 4096];
        let mut unsolicited_bytes = 0_usize;
        loop {
            let count = transport.read(&mut buffer).await?;
            if count == 0 {
                return Err(invalid_input(
                    "radio disconnected while awaiting raw CAT response",
                ));
            }
            let chunk = buffer
                .get(..count)
                .ok_or_else(|| invalid_input("transport returned an invalid byte count"))?;
            codec.feed(chunk).map_err(|error| {
                invalid_input(format!(
                    "CAT framing failed while awaiting the raw preflight response: {error}"
                ))
            })?;
            while let Some(frame) = codec.next_frame() {
                if frame == b"?" || frame == b"N" {
                    return Err(invalid_input(format!(
                        "raw CAT {} query was rejected with {}",
                        String::from_utf8_lossy(mnemonic),
                        String::from_utf8_lossy(&frame)
                    )));
                }
                if mnemonic_matches(&frame, mnemonic) {
                    return Ok(frame);
                }
                unsolicited_bytes = unsolicited_bytes.saturating_add(frame.len() + 1);
                if unsolicited_bytes > MAX_UNSOLICITED_BYTES {
                    return Err(invalid_input(
                        "too much unsolicited CAT/NMEA data while awaiting a response",
                    ));
                }
            }
        }
    })
    .await
    .map_err(|_| invalid_input("raw CAT response timed out"))?
}

async fn drain_stale<T: Transport>(transport: &mut T, codec: &mut Codec) -> BackupResult<()> {
    let mut buffer = [0_u8; 4096];
    let started = Instant::now();
    let mut total = 0_usize;
    loop {
        let Some(remaining) = DRAIN_TOTAL_TIMEOUT.checked_sub(started.elapsed()) else {
            codec.clear();
            return Err(invalid_input(
                "CAT input did not become quiet before the raw preflight query",
            ));
        };
        let wait = DRAIN_QUIET_WINDOW.min(remaining);
        match tokio::time::timeout(wait, transport.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(count)) => {
                let chunk = buffer
                    .get(..count)
                    .ok_or_else(|| invalid_input("transport returned an invalid byte count"))?;
                total = total.saturating_add(chunk.len());
                if total > MAX_UNSOLICITED_BYTES {
                    codec.clear();
                    return Err(invalid_input(
                        "too much stale CAT/NMEA data before the raw preflight query",
                    ));
                }
                codec.feed(chunk).map_err(|error| {
                    invalid_input(format!(
                        "CAT framing failed while draining stale preflight input: {error}"
                    ))
                })?;
                while codec.next_frame().is_some() {}
            }
            Ok(Err(error)) => return Err(Box::new(error)),
            Err(_) if wait == DRAIN_QUIET_WINDOW => break,
            Err(_) => {
                codec.clear();
                return Err(invalid_input(
                    "CAT input did not become quiet before the raw preflight query",
                ));
            }
        }
    }
    codec.clear();
    Ok(())
}

fn mnemonic_matches(frame: &[u8], mnemonic: &[u8]) -> bool {
    frame.get(..2) == Some(mnemonic)
        && (frame.len() == 2 || frame.get(2).is_some_and(|byte| *byte == b' '))
}

fn validate_expected_identity(identity: &RawIdentity) -> BackupResult<()> {
    let firmware_supported = matches!(identity.firmware.as_slice(), b"FV 1.03" | b"FV 1.03.AZM");
    if identity.id == b"ID TH-D75" && firmware_supported && identity.radio_type == b"TY K,2" {
        Ok(())
    } else {
        Err(invalid_input(format!(
            "unsupported raw CAT identity: ID={}, FV={}, TY={}",
            String::from_utf8_lossy(&identity.id),
            String::from_utf8_lossy(&identity.firmware),
            String::from_utf8_lossy(&identity.radio_type)
        )))
    }
}

fn validate_cat_safety_subset(
    cat_safety: &CatSafetySubset,
    machine_checked_read_only: bool,
) -> BackupResult<()> {
    let tnc_off = cat_safety.tnc == b"TN 0,0" || cat_safety.tnc == b"TN 0,1";
    let beacon_method_known = matches!(
        cat_safety.beacon.as_slice(),
        b"PT 0" | b"PT 1" | b"PT 2" | b"PT 3"
    );
    let beacon_safe = if machine_checked_read_only {
        beacon_method_known
    } else {
        cat_safety.beacon == b"PT 0"
    };
    if cat_safety.auto_info == b"AI 0"
        && tnc_off
        && beacon_safe
        && cat_safety.vox == b"VX 0"
        && cat_safety.io_port == b"IO 0"
    {
        Ok(())
    } else {
        Err(invalid_input(format!(
            "the five settings are not as required: AI={}, TN={}, PT={}, VX={}, IO={}; the memory \
             of the radio was not read",
            String::from_utf8_lossy(&cat_safety.auto_info),
            String::from_utf8_lossy(&cat_safety.tnc),
            String::from_utf8_lossy(&cat_safety.beacon),
            String::from_utf8_lossy(&cat_safety.vox),
            String::from_utf8_lossy(&cat_safety.io_port)
        )))
    }
}

/// Reads the memory. After `signal` this ends programming mode after the page.
async fn read_image<T: Transport>(
    radio: &mut Radio<T>,
    signal: impl Future<Output = Signal>,
) -> BackupResult<Vec<u8>> {
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let read = radio.read_memory_image_with_progress(|completed, total| {
        if completed % 100 == 0 || completed == total {
            let percent = u32::from(completed) * 100 / u32::from(total);
            // `eprint!` panics if the terminal is gone.
            let _written = write!(io::stderr(), "\r  Page {completed}/{total} ({percent}%)");
        }
    });
    let image = until_signal(&stop, signal, read).await;
    aeprintln!();
    image
        .map(MemoryImage::into_raw)
        .map_err(|error| invalid_input(format!("{error}; no backup was saved")))
}

fn with_close_result(
    primary: BackupError,
    close: Result<(), impl std::fmt::Display>,
) -> BackupError {
    match close {
        Ok(()) => primary,
        Err(close_error) => invalid_input(format!(
            "{primary}; closing the connection failed too: {close_error}"
        )),
    }
}

fn invalid_input(message: impl Into<String>) -> BackupError {
    Box::new(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::{MockTransport, TransportError};

    type TestResult = BackupResult<()>;

    /// A radio that takes a second for each answer.
    #[derive(Debug)]
    struct Slow(MockTransport);

    impl Transport for Slow {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
            self.0.write(bytes).await
        }

        async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.0.read(buffer).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.0.close().await
        }

        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.0.reopen().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn oversized_raw_response_is_reported_as_a_framing_failure() -> TestResult {
        let mut transport = MockTransport::new();
        transport.pend_when_empty();
        let oversized = vec![b'X'; Codec::MAX_BUFFERED_BYTES + 1];
        transport.expect(b"ID\r", &oversized);
        let mut codec = Codec::new();

        let result = query_raw(&mut transport, &mut codec, b"ID\r").await;
        let Err(error) = result else {
            return Err(invalid_input(
                "oversized raw CAT response unexpectedly produced a frame",
            ));
        };
        assert!(
            error
                .to_string()
                .contains("CAT framing failed while awaiting the raw preflight response")
        );
        transport.assert_complete();
        Ok(())
    }

    /// What the program says if it is stopped `after` the entry into programming
    /// mode, and whether CAT commands are then blocked.
    async fn message_of_a_stop(
        transport: impl Transport,
        after: Duration,
    ) -> BackupResult<(String, bool)> {
        let mut radio = Radio::new(transport);
        let stop = async {
            tokio::time::sleep(after).await;
            Signal::Terminate
        };
        let Err(error) = read_image(&mut radio, stop).await else {
            return Err(invalid_input("a stopped reading returned the memory"));
        };
        Ok((error.to_string(), radio.cat_recovery_required()))
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_stop_within_a_page_the_radio_ends_the_page_first() -> TestResult {
        let page = programming::WritableMcpPage::new(0)?;
        let mut transport = MockTransport::new();
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        transport.expect(
            &programming::build_read_command(page.page()),
            programming::build_write_command(page, &[0; programming::PAGE_SIZE]),
        );
        transport.expect(&[programming::ACK], &[programming::ACK]);
        transport.expect(&[programming::EXIT], &[programming::ACK]);
        transport.expect(b"ID\r", b"ID TH-D75\r");

        let after = Duration::from_millis(1500);
        let (message, blocked) = message_of_a_stop(Slow(transport), after).await?;
        assert!(!blocked, "{message}");
        assert!(message.contains("is not in programming mode"), "{message}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_page_that_never_ends_the_radio_must_be_switched_off() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let first_page = programming::McpPage::new(0)?;
        transport.expect_hang(&programming::build_read_command(first_page));

        let (message, blocked) = message_of_a_stop(transport, Duration::from_secs(1)).await?;
        assert!(blocked, "the radio may be in programming mode");
        assert!(
            message.starts_with("the program was stopped (signal ")
                && message.contains("switch the radio off and on")
                && message.ends_with("no backup was saved"),
            "{message}"
        );
        assert!(!message.contains("is not in"), "{message}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_stop_between_two_pages_the_radio_answers_again() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        transport.expect(&[programming::EXIT], &[programming::ACK]);
        transport.expect(b"ID\r", b"ID TH-D75\r");

        let (message, blocked) = message_of_a_stop(transport, Duration::from_millis(20)).await?;
        assert!(!blocked, "{message}");
        assert_eq!(
            message,
            "the program was stopped (signal termination); the radio is not in programming mode, \
             and its memory is unchanged; no backup was saved"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[derive(Debug)]
    struct PrivateTestDirectory(PathBuf);

    #[cfg(unix)]
    impl PrivateTestDirectory {
        fn create(label: &str) -> BackupResult<Self> {
            use std::os::unix::fs::DirBuilderExt;
            use std::time::{SystemTime, UNIX_EPOCH};

            let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let path = std::env::temp_dir().canonicalize()?.join(format!(
                "kenwood-config-backup-{label}-{}-{unique}",
                std::process::id()
            ));
            let mut builder = std::fs::DirBuilder::new();
            let configured = builder.mode(0o700);
            configured.create(&path)?;
            Ok(Self(path))
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn names(&self) -> io::Result<Vec<std::ffi::OsString>> {
            std::fs::read_dir(&self.0)?
                .map(|entry| Ok(entry?.file_name()))
                .collect()
        }
    }

    #[cfg(unix)]
    impl Drop for PrivateTestDirectory {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    #[test]
    fn arguments_require_explicit_port_and_absolute_output() -> TestResult {
        let parsed = parse_args_from(
            [
                "--port",
                "/dev/cu.usbmodem101",
                "--output",
                "/private/backup.bin",
            ]
            .map(str::to_owned),
        )?;
        assert_eq!(
            parsed,
            Config {
                port: "/dev/cu.usbmodem101".to_owned(),
                output: PathBuf::from("/private/backup.bin"),
                machine_checked_read_only: false,
            }
        );
        assert!(parse_args_from(Vec::<String>::new()).is_err());
        assert!(parse_args_from(["--port", "/dev/cu.usbmodem101"].map(str::to_owned)).is_err());
        Ok(())
    }

    #[test]
    fn machine_checked_read_only_mode_is_explicit_and_order_independent() -> TestResult {
        let parsed = parse_args_from(
            [
                "--machine-checked-read-only",
                "--output",
                "/private/backup.bin",
                "--port",
                "/dev/cu.usbmodem101",
            ]
            .map(str::to_owned),
        )?;
        assert!(parsed.machine_checked_read_only);
        assert!(
            parse_args_from(
                [
                    "--machine-checked-read-only",
                    "--machine-checked-read-only",
                    "--port",
                    "/dev/cu.usbmodem101",
                    "--output",
                    "/private/backup.bin",
                ]
                .map(str::to_owned),
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn confirmation_is_byte_exact_apart_from_line_ending() {
        assert_eq!(strip_line_ending("phrase\n"), "phrase");
        assert_eq!(strip_line_ending("phrase\r\n"), "phrase");
        assert_eq!(strip_line_ending("phrase "), "phrase ");
        assert_eq!(strip_line_ending("phrase\n\n"), "phrase\n");
    }

    #[test]
    fn identity_and_limited_cat_safety_subset_are_exact() {
        let identity = RawIdentity {
            id: b"ID TH-D75".to_vec(),
            firmware: b"FV 1.03".to_vec(),
            radio_type: b"TY K,2".to_vec(),
        };
        assert!(validate_expected_identity(&identity).is_ok());

        let azimuth_firmware = RawIdentity {
            id: b"ID TH-D75".to_vec(),
            firmware: b"FV 1.03.AZM".to_vec(),
            radio_type: b"TY K,2".to_vec(),
        };
        assert!(validate_expected_identity(&azimuth_firmware).is_ok());

        let extended_firmware = RawIdentity {
            firmware: b"FV 1.03.000".to_vec(),
            ..identity
        };
        assert!(validate_expected_identity(&extended_firmware).is_err());

        let cat_safety = CatSafetySubset {
            auto_info: b"AI 0".to_vec(),
            tnc: b"TN 0,0".to_vec(),
            beacon: b"PT 0".to_vec(),
            vox: b"VX 0".to_vec(),
            io_port: b"IO 0".to_vec(),
        };
        assert!(validate_cat_safety_subset(&cat_safety, false).is_ok());

        let automatic_beacon_with_tnc_off = CatSafetySubset {
            beacon: b"PT 2".to_vec(),
            ..cat_safety.clone()
        };
        assert!(validate_cat_safety_subset(&automatic_beacon_with_tnc_off, true).is_ok());
        assert!(validate_cat_safety_subset(&automatic_beacon_with_tnc_off, false).is_err());

        let rejected_cat_safety = CatSafetySubset {
            tnc: b"TN 2,0".to_vec(),
            ..cat_safety
        };
        assert!(validate_cat_safety_subset(&rejected_cat_safety, true).is_err());
    }

    #[test]
    fn mnemonic_matching_requires_a_token_boundary() {
        assert!(mnemonic_matches(b"ID TH-D75", b"ID"));
        assert!(mnemonic_matches(b"ID", b"ID"));
        assert!(!mnemonic_matches(b"IDENTITY", b"ID"));
        assert!(!mnemonic_matches(b"FV 1.03", b"ID"));
    }

    #[cfg(unix)]
    #[test]
    fn staging_does_not_create_the_final_name_and_cleans_up() -> TestResult {
        let directory = PrivateTestDirectory::create("stage")?;
        let final_path = directory.path().join("backup.bin");
        let staged = OutputTarget::prepare(&final_path)?.stage()?;

        assert!(
            !final_path.try_exists()?,
            "staging must not reserve the final output name"
        );
        assert_eq!(
            directory.names()?.len(),
            1,
            "the private staging file must exist while staged"
        );
        drop(staged);
        assert!(
            directory.names()?.is_empty(),
            "dropping an unpublished stage must leave neither the staging file nor an output"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_file_with_other_bytes_is_no_backup() -> TestResult {
        let directory = PrivateTestDirectory::create("readback")?;
        let path = directory.path().join("backup.bin");
        let image = [1_u8, 2, 3, 4];
        std::fs::write(&path, image)?;
        verify_readback(&File::open(&path)?, &image)?;
        for other in [[1_u8, 2, 3].as_slice(), &[1, 2, 3, 5], &[1, 2, 3, 4, 5]] {
            std::fs::write(&path, other)?;
            assert!(
                verify_readback(&File::open(&path)?, &image).is_err(),
                "{other:?} passed for {image:?}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn publication_is_exact_durable_and_leaves_one_name() -> TestResult {
        let directory = PrivateTestDirectory::create("publish")?;
        let final_path = directory.path().join("backup.bin");
        let image = vec![0xa5; programming::TOTAL_SIZE];
        let published = OutputTarget::prepare(&final_path)?
            .stage()?
            .publish(&image)?;

        assert_eq!(published, final_path);
        assert_eq!(std::fs::read(&published)?, image);
        assert_eq!(
            std::fs::metadata(&published)?.mode() & 0o777,
            0o600,
            "only the user may read the backup"
        );
        assert_eq!(
            directory.names()?,
            ["backup.bin"],
            "successful publication must remove the staging name"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn publication_never_clobbers_a_name_created_after_staging() -> TestResult {
        let directory = PrivateTestDirectory::create("no-clobber")?;
        let final_path = directory.path().join("backup.bin");
        let staged = OutputTarget::prepare(&final_path)?.stage()?;
        let sentinel = b"belongs to another creator";
        std::fs::write(&final_path, sentinel)?;

        let image = vec![0x5a; programming::TOTAL_SIZE];
        assert!(
            staged.publish(&image).is_err(),
            "publication must fail when the final name appears after staging"
        );
        assert_eq!(std::fs::read(&final_path)?, sentinel);
        assert_eq!(
            directory.names()?,
            ["backup.bin"],
            "failed no-clobber publication must remove only its own staging file"
        );
        assert!(
            OutputTarget::prepare(&final_path)?.stage().is_err(),
            "an existing backup must be refused before the port is opened"
        );
        Ok(())
    }
}
