#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::future::Future;
use std::io::IsTerminal as _;
use std::num::NonZeroU32;

use clap::error::ErrorKind;
use clap::{Parser, ValueEnum};
use cli_console::logging::LogOptions;
use cli_console::runtime::Runtime;
use cli_console::{
    Exit, Layout, Settings, Signal, Stream, UtcOffset, aprintln, configure, explain, finish,
};
use dstar_gateway_core::RoutingCallsign;
use kenwood_thd75::LinkDiagnosis;
use kenwood_thd75::radio::programming::DetachedMcpPageUpdate;
use kenwood_thd75::transport::EitherTransport;
use kenwood_thd75::types::{DvGatewayMode, FirmwareIdentity, PcOutputInterface};
use kenwood_thd75::{DstarGateway, Error, FirmwareProfile, Radio};
use mmdvm::dstar::DstarModemConfig;
use mmdvm_core::{ModemMode, ModemStatus};
// Only `tests/terminal` uses it.
#[cfg(all(test, unix))]
use rustix as _;

use crate::command::{Command, Help};
use crate::script::Script;
use crate::session::{Session, SessionOptions};
use crate::signals::{SignalError, SignalRouter, routed_signal};

mod aprs_args;
mod aprs_mode;
mod backup;
mod cat_monitor;
mod channel;
mod check;
mod command;
mod commands;
mod confirm;
mod help_text;
mod journal;
#[cfg(feature = "testing")]
mod mock_scenarios;
mod output;
#[cfg(test)]
mod process_tests;
mod profile;
#[cfg(test)]
mod programming_script;
mod script;
mod session;
mod signals;
mod transport;
mod verbosity;

/// Lines that `last` can repeat unless `--history-lines` says otherwise.
const HISTORY_LINES: usize = 30;

/// What the serial port of `--port` leads to.
#[derive(Clone, Copy, Debug, ValueEnum)]
enum PortInterface {
    /// The USB port of the radio.
    Usb,
    /// The paired radio.
    Bluetooth,
}

impl From<PortInterface> for PcOutputInterface {
    fn from(interface: PortInterface) -> Self {
        match interface {
            PortInterface::Usb => Self::Usb,
            PortInterface::Bluetooth => Self::Bluetooth,
        }
    }
}

/// Commands that work on files and open no radio.
#[derive(clap::Subcommand, Debug)]
enum Subcommand {
    /// Compare backups, find channels, or try a channel command on a backup.
    #[command(subcommand)]
    Backup(backup::Command),

    /// Show, compare and import the profiles of display and sound settings
    ///
    /// Actions: fields, list, journal,
    /// inspect NAME, compare NAME NAME,
    /// import NAME BACKUP [SETTING...] and diff NAME BACKUP.
    ///
    /// NAME is home, mobile, travel or emergency. import needs a profile that
    /// is empty and, without SETTING, takes all 16 settings.
    ///
    /// Actions that connect to the radio: save NAME [SETTING...],
    /// preview NAME and diff NAME. `help profile` tells what works in a
    /// session.
    #[command(verbatim_doc_comment)]
    Profile {
        /// Action with its values, such as `import travel saved.d75 beep`.
        #[arg(required = true, value_name = "ACTION")]
        operation: Vec<String>,
    },

    /// Test samples of the output against rules for screen readers.
    ///
    /// Exit code 0 says that every sample follows the eight tested rules.
    Check,
}

/// Controls a Kenwood TH-D75 from a terminal, in lines for a screen reader.
///
/// Without a command the program connects to the radio and asks for commands
/// until `quit`. With one it runs that command and ends.
#[derive(Parser, Debug)]
#[command(
    version,
    override_usage = "thd75-repl [OPTIONS] [COMMAND]...",
    disable_help_subcommand = true,
    subcommand_help_heading = "Commands for files, without a radio"
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each `bool` is an option of the command line"
)]
struct Cli {
    #[command(subcommand)]
    command_mode: Option<Subcommand>,

    /// Port of the radio, such as `/dev/cu.usbmodem101` or `COM5`.
    ///
    /// Without it the program takes the radio on USB, else the paired one.
    /// On macOS and Linux a Bluetooth address selects one paired radio,
    /// such as `--port 00-11-22-33-44-55`. On Windows name the port of a
    /// paired radio and add `--port-interface bluetooth`.
    #[arg(short, long, verbatim_doc_comment)]
    port: Option<String>,

    /// What the port is, if its name does not tell.
    ///
    /// Say it for a `COM` port and for a link to a port.
    #[arg(long, value_enum, requires = "port", value_name = "INTERFACE")]
    port_interface: Option<PortInterface>,

    /// Show model, firmware, Bluetooth and TNC of the radio, then end.
    ///
    /// Nothing is changed, and the first error ends it.
    #[arg(long, conflicts_with_all = ["script", "command", "exit_terminal_mode", "set_gateway_off"])]
    diagnose: bool,

    /// Speed of the USB port. Bluetooth has its own.
    #[arg(short, long, default_value = "115200")]
    baud: NonZeroU32,

    /// Put the time of day in UTC before every line, such as `[14:32:07]`.
    #[arg(short, long)]
    timestamps: bool,

    /// Put the local time before every line.
    ///
    /// Its offset from UTC is read once, at the start. If the system does
    /// not know it, the program prints a warning and shows UTC.
    #[arg(long, verbatim_doc_comment)]
    local_time: bool,

    /// Put the time at this offset from UTC before every line.
    ///
    /// Such as `+05:30`, `-08:00` or `+0530`.
    #[arg(long, allow_hyphen_values = true, value_name = "OFFSET")]
    utc_offset: Option<UtcOffset>,

    #[command(flatten)]
    log: LogOptions,

    /// Run the commands of a file, one in each line, then end.
    ///
    /// `-` is the standard input. Empty lines and lines that start with `#`
    /// are skipped. It goes on after a wrong command and after one that the
    /// radio refuses, and ends at `quit` or with the file.
    #[arg(
        long,
        value_name = "FILE",
        verbatim_doc_comment,
        conflicts_with = "command"
    )]
    script: Option<std::path::PathBuf>,

    /// Use a scripted radio, for the tests of this program.
    #[cfg(feature = "testing")]
    #[arg(long, value_name = "SCENARIO")]
    mock_radio: Option<String>,

    /// Number of the latest lines that `last` can repeat; 0 for none.
    #[arg(long, default_value_t = HISTORY_LINES, value_name = "LINES")]
    history_lines: usize,

    /// Transmit without asking first.
    ///
    /// A script needs it for each command that asks: nobody can answer
    /// there. `help confirm` names them.
    #[arg(long, verbatim_doc_comment)]
    yes: bool,

    /// Wait until you turn DV Gateway off at the radio, then connect again.
    ///
    /// For a radio that is in DV Gateway mode (Menu 650) on this connection.
    #[arg(long)]
    exit_terminal_mode: bool,

    /// Turn DV Gateway (Menu 650) off, then end.
    ///
    /// It needs the connection that takes commands: USB while the radio is
    /// a modem over Bluetooth (Menu 985), and the other way round. The
    /// setting is written to the memory of the radio, which starts again.
    #[arg(
        long,
        verbatim_doc_comment,
        conflicts_with_all = ["script", "command", "exit_terminal_mode"]
    )]
    set_gateway_off: bool,

    /// One command, such as `status` or `tune b 446.100`
    ///
    /// `help` lists them. Options come before the command. The exit code is 0
    /// when it succeeded, 1 when it failed and 2 when it is written wrong.
    #[arg(trailing_var_arg = true, verbatim_doc_comment)]
    command: Vec<String>,
}

impl Cli {
    /// The words of the command, as the prompt gives them. One argument can
    /// have all of them.
    fn words(&self) -> Vec<&str> {
        if let Some(Subcommand::Profile { operation }) = &self.command_mode {
            return std::iter::once("profile").chain(words(operation)).collect();
        }
        match self.command.as_slice() {
            [line] => line.split_whitespace().collect(),
            arguments => words(arguments),
        }
    }

    /// Check what the option parser cannot, before anything is opened, and
    /// return the command for the prompt that the command line has. Those for
    /// files stay in `command_mode`.
    fn validate(&self) -> Result<Option<Command>, clap::Error> {
        let other_task = self.script.is_some()
            || self.diagnose
            || self.exit_terminal_mode
            || self.set_gateway_off;
        if self.command_mode.is_some() && other_task {
            return Err(clap::Error::raw(
                ErrorKind::ArgumentConflict,
                "backup, profile and check stand alone. Use them without --script, \
                 --diagnose, --exit-terminal-mode and --set-gateway-off.",
            ));
        }
        self.command()
            .map_err(|error| clap::Error::raw(ErrorKind::ValueValidation, error))
    }

    fn command(&self) -> AppResult<Option<Command>> {
        match &self.command_mode {
            // Some actions of `profile` need a radio.
            Some(Subcommand::Profile { operation })
                if profile::Command::parse(&words(operation)).is_err() => {}
            Some(Subcommand::Backup(backup::Command::Plan { operation, .. })) => {
                let _operation = channel::parse(&words(operation))?;
                return Ok(None);
            }
            Some(_) => return Ok(None),
            None if self.command.is_empty() => return Ok(None),
            None => {}
        }
        let command = Command::parse_alone(&self.words())?;
        if self.exit_terminal_mode && matches!(command, Command::Dstar(_)) {
            return Err(DstarStartError::ConflictingExit.into());
        }
        Ok(Some(command))
    }

    /// Check the `dstar` commands of a script before the radio is opened, and
    /// return whether there are any: they need the modem of the radio.
    fn needs_modem(&self, script: &Script) -> Result<bool, DstarStartError> {
        let mut needs_modem = false;
        for command in script.commands() {
            let words: Vec<_> = command.split_whitespace().collect();
            if matches!(words.first(), Some(word) if word.eq_ignore_ascii_case("dstar")) {
                let _config = parse_dstar_command(&words)?;
                needs_modem = true;
            }
        }
        if needs_modem && self.exit_terminal_mode {
            return Err(DstarStartError::ConflictingExit);
        }
        Ok(needs_modem)
    }

    /// Open the connection to the radio.
    ///
    /// A serial port registers itself with the runtime while it opens.
    /// Bluetooth on macOS has a process of its own.
    fn open(&self, runtime: &Runtime) -> AppResult<transport::OpenedTransport> {
        #[cfg(feature = "testing")]
        if let Some(scenario) = &self.mock_radio {
            let mock = mock_scenarios::build(scenario).ok_or_else(|| {
                format!(
                    "Unknown mock scenario: {scenario}. Known: {}.",
                    mock_scenarios::NAMES.join(", ")
                )
            })?;
            return Ok(transport::OpenedTransport {
                label: format!("mock:{scenario}"),
                transport: EitherTransport::Mock(mock),
                endpoint_interface: transport::EndpointInterface::Known(PcOutputInterface::Usb),
            });
        }
        let _reactor = runtime.handle().enter();
        transport::discover_and_open(
            self.port.as_deref(),
            self.baud,
            self.port_interface.map(PcOutputInterface::from),
        )
    }
}

fn main() -> Exit {
    // Help and usage errors follow the layout, too.
    configure(Settings {
        layout: Layout::Ascii,
        ..Settings::default()
    });
    let cli: Cli = match cli_console::parse() {
        Ok(cli) => cli,
        Err(exit) => return exit,
    };
    configure_process(&cli);
    let command = match cli.validate() {
        Ok(command) => command,
        Err(error) => return explain(&error),
    };
    let exit = finish(run(&cli, command));
    let signal = *routed_signal();
    signal.map_or(exit, Exit::Signal)
}

/// Apply the options for messages and transmit confirmation to this process.
fn configure_process(cli: &Cli) {
    let mut unknown_offset = None;
    let timestamps = match cli.utc_offset {
        None if cli.local_time => Some(local_offset().unwrap_or_else(|error| {
            unknown_offset = Some(error);
            UtcOffset::UTC
        })),
        None if cli.timestamps => Some(UtcOffset::UTC),
        offset => offset,
    };
    configure(Settings {
        layout: Layout::Ascii,
        timestamps,
        history: cli.history_lines,
    });
    if let Some(error) = unknown_offset {
        aprintln!("{}", output::local_offset_unavailable(error));
    }
    if cli.yes {
        confirm::set_required(false);
    }
    // A prompt cannot be answered from a script or a pipe without taking the
    // next command for the answer.
    if cli.script.is_some() || !std::io::stdin().is_terminal() {
        confirm::set_script_mode(true);
    }
}

/// Offset of the local time from UTC at this moment.
fn local_offset() -> AppResult<UtcOffset> {
    let offset = time::UtcOffset::current_local_offset()?;
    Ok(UtcOffset::from_minutes(offset.whole_minutes())?)
}

/// The words of a command, as the prompt gives them.
fn words(operation: &[String]) -> Vec<&str> {
    operation.iter().map(String::as_str).collect()
}

fn run_offline(command: &Subcommand) -> AppResult<()> {
    match command {
        Subcommand::Backup(action) => action.run(),
        Subcommand::Profile { operation } => {
            profile::Command::parse(&words(operation))?.run_offline()
        }
        Subcommand::Check => {
            if check::run() {
                Ok(())
            } else {
                Err("some samples break a rule for screen readers".into())
            }
        }
    }
}

/// Read the commands of a script, or say which file cannot be read.
fn load_script(path: &std::path::Path) -> Result<Script, String> {
    Script::from_path(path)
        .map_err(|error| format!("Cannot read script {}: {error}", path.display()))
}

/// Answer `help`. Without a word after it, it lists `commands`.
fn print_help(help: &Help, commands: &str) {
    match help {
        Help::Commands => aprintln!("{commands}"),
        Help::All => {
            for text in help_text::topics() {
                aprintln!("{text}");
                aprintln!();
            }
        }
        Help::About(text) => aprintln!("{text}"),
    }
}

/// Do what the command line asks for. `command` is the one that it has for the
/// prompt.
fn run(cli: &Cli, command: Option<Command>) -> AppResult<Exit> {
    // These need no radio.
    match (&command, &cli.command_mode) {
        (Some(Command::Help(help)), _) => {
            print_help(help, help_text::CAT_COMMANDS);
            return Ok(Exit::Success);
        }
        (Some(Command::Quit), _) => return Ok(Exit::Success),
        (Some(Command::Check), _) => {
            return run_offline(&Subcommand::Check).map(|()| Exit::Success);
        }
        (None, Some(offline)) => return run_offline(offline).map(|()| Exit::Success),
        _ => {}
    }

    let script = cli.script.as_deref().map(load_script).transpose()?;
    let needs_modem = match &script {
        Some(script) => cli.needs_modem(script)?,
        None => matches!(command, Some(Command::Dstar(_))),
    };

    // The log starts before the connection, so that it has all of its steps.
    let log = cli.log.start(env!("CARGO_PKG_NAME"));
    log.announce(Stream::Stdout);

    let runtime = Runtime::new()?;
    let transport::OpenedTransport {
        label,
        transport,
        endpoint_interface: interface,
    } = cli.open(&runtime)?;
    tracing::debug!(label, ?interface, "opened the port");

    if cli.diagnose {
        aprintln!("{}", output::port(&label));
        return runtime
            .block_on(diagnose(transport, interface))
            .map(|()| Exit::Success);
    }
    if cli.set_gateway_off {
        aprintln!("{}", output::port(&label));
        return runtime
            .block_on(run_set_gateway_off(transport))
            .map(|()| Exit::Success);
    }
    let options = SessionOptions {
        label,
        interface,
        needs_modem,
        exit_terminal_mode: cli.exit_terminal_mode,
    };
    runtime.block_on(async {
        let session = Session::start(transport, options).await?;
        let Some(command) = command else {
            return session.run(script).await.map(|()| Exit::Success);
        };
        let name = cli.words().first().map(|word| word.to_lowercase());
        session.run_alone(&name.unwrap_or_default(), command).await
    })
}

async fn diagnose<T: kenwood_transport::Transport>(
    transport: T,
    interface: transport::EndpointInterface,
) -> AppResult<()> {
    let mut radio = Radio::new(transport);
    let result = radio.inspect_cat().await.map_err(Into::into);
    let closed = radio.disconnect().await.map_err(Into::into);
    let report = finish_with_cleanup(result, closed)?;
    let profile = FirmwareProfile::from_identity(&report.firmware);
    let firmware = match profile {
        FirmwareProfile::StandardCat => "Kenwood",
        FirmwareProfile::AzimuthAutomation => "Azimuth",
        FirmwareProfile::Unknown => "not known to this program",
    };
    match interface {
        transport::EndpointInterface::Known(value) => aprintln!("Interface: {value}"),
        transport::EndpointInterface::UnspecifiedExplicitPort => {
            aprintln!("Interface: unknown, --port-interface can tell it");
        }
    }
    aprintln!("Model: {}", report.model);
    aprintln!("Type: {}", report.identity.model_code());
    aprintln!("Firmware: {} ({firmware})", report.firmware);
    let availability = |supported| {
        if supported {
            "available"
        } else {
            "not available"
        }
    };
    aprintln!(
        "Command GM: {}",
        availability(profile.supports_bare_gps_mode())
    );
    aprintln!(
        "Command GW: {}",
        availability(profile.supports_bare_gateway())
    );
    aprintln!("{}", output::bluetooth(report.bluetooth_enabled));
    aprintln!(
        "{}",
        output::tnc_mode_read(report.tnc.mode, report.tnc.data_band)
    );
    aprintln!("Port closed. Nothing was changed.");
    Ok(())
}

type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Two errors: that of an operation, and that of what had to follow it.
#[derive(Debug)]
struct CleanupFailure {
    operation: Box<dyn std::error::Error + Send + Sync>,
    cleanup: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for CleanupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; then another error followed: {}",
            self.operation, self.cleanup
        )
    }
}

impl std::error::Error for CleanupFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.operation.as_ref())
    }
}

fn finish_with_cleanup<T>(operation: AppResult<T>, cleanup: AppResult<()>) -> AppResult<T> {
    match (operation, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(operation), Err(cleanup)) => Err(Box::new(CleanupFailure { operation, cleanup })),
    }
}

// ---------------------------------------------------------------------------
// End of DV Gateway mode
// ---------------------------------------------------------------------------

/// Wait until the user has set Menu 650 to Off, then open the same port again
/// and read model, firmware and serial number.
///
/// At the end of the input and after a failure it closes the connection.
async fn guide_exit_terminal_mode<T: kenwood_transport::Transport>(
    radio: Radio<T>,
) -> AppResult<RestoredCat<T>> {
    aprintln!("The radio is in DV Gateway mode and takes no commands here.");
    aprintln!("Set DV Gateway (Menu 650) to Off at the radio, then press Enter.");
    let response = match cli_console::check() {
        Ok(()) => read_guidance_response(&mut std::io::stdin().lock()).map_err(Into::into),
        Err(error) => Err(error.into()),
    };
    finish_terminal_exit(radio, response).await
}

/// A radio that takes commands again, and what it said about itself.
struct RestoredCat<T: kenwood_transport::Transport> {
    radio: Radio<T>,
    identity: kenwood_thd75::radio::RadioInfo,
    firmware: FirmwareIdentity,
}

/// The port is open, but no session can start on it.
#[derive(Debug)]
enum StartupFailure {
    /// The radio takes no commands, and is no D-STAR modem that the program
    /// could use.
    NoCommands {
        label: String,
        diagnosis: LinkDiagnosis,
    },
    /// Another model answered.
    OtherModel { label: String, error: Error },
}

impl std::fmt::Display for StartupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoCommands { label, diagnosis } => {
                write!(f, "{label}: {}", diagnosis.guidance())
            }
            Self::OtherModel { label, error } => {
                write!(f, "{label}: {error}. Choose another port with --port.")
            }
        }
    }
}

impl std::error::Error for StartupFailure {}

/// Open the port again, if the user has answered.
async fn finish_terminal_exit<T: kenwood_transport::Transport>(
    mut radio: Radio<T>,
    response: AppResult<()>,
) -> AppResult<RestoredCat<T>> {
    if let Err(error) = response {
        return finish_with_cleanup(Err(error), radio.disconnect().await.map_err(Into::into));
    }
    aprintln!("Connecting again.");
    let reconnect: AppResult<_> = async {
        radio.reconnect().await?;
        let identity = radio.identify().await?;
        let firmware = radio.get_firmware_version().await?;
        let _serial = radio.get_serial_information().await?;
        Ok((identity, firmware))
    }
    .await;
    let (identity, firmware) = match reconnect {
        Ok(identity) => identity,
        Err(error) => {
            return finish_with_cleanup(Err(error), radio.disconnect().await.map_err(Into::into));
        }
    };
    Ok(RestoredCat {
        radio,
        identity,
        firmware,
    })
}

/// Wait for the Enter key: any line of up to 64 bytes.
fn read_guidance_response(reader: &mut impl std::io::BufRead) -> std::io::Result<()> {
    let mut line = String::new();
    let mut bounded = std::io::Read::take(reader, 65);
    if std::io::BufRead::read_line(&mut bounded, &mut line)? == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "the input ended before the Enter key; the connection was closed",
        ));
    }
    if line.len() > 64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the answer has more than 64 bytes; the connection was closed",
        ));
    }
    Ok(())
}

/// Do what `--set-gateway-off` asks: write Off to Menu 650, unless it is off.
///
/// After the write the radio starts again, and this connection ends.
async fn run_set_gateway_off<T: kenwood_transport::Transport>(transport: T) -> AppResult<()> {
    // Not `Radio::connect_with_tnc_exit`: when the radio does not answer at
    // once, that turns the TNC off.
    let mut radio = Radio::new(transport);
    let target = match inspect_gateway_target(&mut radio).await {
        Ok(target) => target,
        Err(error) => {
            let cleanup = radio.disconnect().await.map_err(Into::into);
            return finish_with_cleanup(Err(error), cleanup);
        }
    };
    let GatewayTarget { firmware, mode } = target;
    aprintln!("Radio: TH-D75, firmware {firmware}.");
    if let Some(gateway) = mode {
        aprintln!("DV Gateway (Menu 650): {gateway}.");
        if gateway == DvGatewayMode::Off {
            radio.disconnect().await?;
            aprintln!("Nothing was written.");
            return Ok(());
        }
    }

    aprintln!("Setting DV Gateway to Off in the memory of the radio.");
    let guard =
        SignalRouter::install().and_then(|signals| signals.begin_critical().map_err(Into::into));
    let mut critical_signals = match guard {
        Ok(guard) => guard,
        Err(error) => {
            let cleanup = radio.disconnect().await.map_err(Into::into);
            return finish_with_cleanup(Err(error), cleanup);
        }
    };
    let operation = clear_gateway_mode_with_interrupt(&mut radio, critical_signals.recv()).await;
    let late_signal = critical_signals.finish().err();

    match operation {
        InterruptibleMcpOperation::Completed(Ok(update)) if late_signal.is_none() => {
            finish_gateway_clear(radio, update).await
        }
        InterruptibleMcpOperation::Completed(Ok(update)) => {
            let signal = late_signal.ok_or(SignalError::RouterStopped)?;
            let cleanup = finish_gateway_clear(radio, update).await;
            finish_with_cleanup(Err(signal.into()), cleanup)
        }
        InterruptibleMcpOperation::Completed(Err(error)) => {
            gateway_clear_failure(radio, error, late_signal).await
        }
        InterruptibleMcpOperation::Interrupted { signal, completion } => match completion {
            Ok(update) => {
                let signal = signal.map_or_else(|error| error, SignalError::Received);
                let cleanup = finish_gateway_clear(radio, update).await;
                finish_with_cleanup(Err(signal.into()), cleanup)
            }
            Err(error) => {
                let interruption = signal.map_or_else(|error| error, SignalError::Received);
                gateway_clear_failure(radio, error, Some(interruption)).await
            }
        },
    }
}

#[derive(Debug)]
struct GatewayTarget {
    firmware: FirmwareIdentity,
    mode: Option<DvGatewayMode>,
}

/// Check the radio, and read Menu 650 if its firmware has a command for it.
async fn inspect_gateway_target<T: kenwood_transport::Transport>(
    radio: &mut Radio<T>,
) -> AppResult<GatewayTarget> {
    radio.verify_mcp_schema_target().await?;
    let firmware = match radio.cached_firmware_version() {
        Some(firmware) => firmware.clone(),
        None => radio.get_firmware_version().await?,
    };
    let _serial = radio.get_serial_information().await?;
    let mode = if FirmwareProfile::from_identity(&firmware).supports_bare_gateway() {
        Some(radio.read_gateway().await?)
    } else {
        None
    };
    Ok(GatewayTarget { firmware, mode })
}

async fn finish_gateway_clear<T: kenwood_transport::Transport>(
    radio: Radio<T>,
    update: DetachedMcpPageUpdate,
) -> AppResult<()> {
    match update {
        DetachedMcpPageUpdate::UnchangedCatReady => {
            radio.disconnect().await?;
            aprintln!("DV Gateway was off already. Nothing was written.");
        }
        DetachedMcpPageUpdate::ChangedRadioRebooting => {
            radio.disconnect().await?;
            aprintln!("DV Gateway is off now. The radio starts again.");
        }
    }
    Ok(())
}

async fn gateway_clear_failure<T: kenwood_transport::Transport>(
    radio: Radio<T>,
    error: Error,
    interruption: Option<SignalError>,
) -> AppResult<()> {
    let requires_recovery = error.requires_recovery() || radio.cat_recovery_required();
    let close_error = radio.disconnect().await.err();
    Err(Box::new(GatewayClearFailure {
        operation: error,
        close_error,
        interruption,
        requires_recovery,
    }))
}

#[derive(Debug)]
struct GatewayClearFailure {
    operation: Error,
    close_error: Option<Error>,
    interruption: Option<SignalError>,
    requires_recovery: bool,
}

impl std::fmt::Display for GatewayClearFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(signal) = &self.interruption {
            write!(f, "{signal}; ")?;
        }
        write!(f, "setting Menu 650 to Off failed: {}.", self.operation)?;
        if let Some(error) = &self.close_error {
            write!(f, " Closing the connection failed, too: {error}.")?;
        }
        if self.requires_recovery {
            f.write_str(" The radio may still wait in programming mode: turn it off and on.")?;
        }
        Ok(())
    }
}

impl std::error::Error for GatewayClearFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.operation)
    }
}

/// Result of a write that a signal does not stop halfway: with a signal, the
/// write still ran to its end.
#[derive(Debug)]
enum InterruptibleMcpOperation {
    Completed(Result<DetachedMcpPageUpdate, Error>),
    Interrupted {
        signal: Result<Signal, SignalError>,
        completion: Result<DetachedMcpPageUpdate, Error>,
    },
}

/// Write Off to Menu 650, unless it is off, and notice a signal meanwhile.
async fn clear_gateway_mode_with_interrupt<T: kenwood_transport::Transport, I>(
    radio: &mut Radio<T>,
    interrupt: I,
) -> InterruptibleMcpOperation
where
    I: Future<Output = Result<Signal, SignalError>>,
{
    let operation = radio.disable_dv_gateway_detached();
    tokio::pin!(operation);
    tokio::pin!(interrupt);
    tokio::select! {
        biased;
        result = &mut operation => InterruptibleMcpOperation::Completed(result),
        signal = &mut interrupt => {
            // Stopping here would leave the radio in programming mode.
            let completion = operation.await;
            InterruptibleMcpOperation::Interrupted { signal, completion }
        },
    }
}

/// Read the callsign of `dstar start`, without a radio.
fn parse_dstar_start(args: &[&str]) -> Result<DstarModemConfig, DstarStartError> {
    let Some(raw_callsign) = args.first() else {
        return Err(DstarStartError::Usage);
    };
    if args.len() > 2 {
        return Err(DstarStartError::Usage);
    }

    let callsign = raw_callsign.to_ascii_uppercase();
    let modem_config = DstarModemConfig::new(&callsign).map_err(DstarStartError::Identity)?;
    let _routing =
        RoutingCallsign::try_from(modem_config.callsign()).map_err(DstarStartError::Routing)?;
    if args.len() == 2 {
        return Err(DstarStartError::ReflectorUnsupported);
    }
    Ok(modem_config)
}

/// Read a `dstar` command, at the prompt or before the radio is opened.
fn parse_dstar_command(parts: &[&str]) -> Result<DstarModemConfig, DstarStartError> {
    match parts {
        [_, action, args @ ..] if action.eq_ignore_ascii_case("start") => parse_dstar_start(args),
        _ => Err(DstarStartError::Usage),
    }
}

#[derive(Debug)]
enum DstarStartError {
    Usage,
    Identity(mmdvm::dstar::DstarConfigError),
    Routing(dstar_gateway_core::TypeError),
    ReflectorUnsupported,
    RequiresTerminal,
    ConflictingExit,
}

impl std::fmt::Display for DstarStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage => f.write_str("usage: dstar start <callsign>"),
            Self::Identity(error) => write!(f, "invalid callsign: {error}"),
            Self::Routing(error) => write!(f, "invalid callsign: {error}"),
            Self::ReflectorUnsupported => f.write_str(
                "dstar start cannot link a reflector; it only checks the modem. \
                 Enter it without the reflector",
            ),
            Self::RequiresTerminal => f.write_str(
                "dstar start needs a radio that is in DV Gateway mode on this connection. \
                 See help dstar",
            ),
            Self::ConflictingExit => {
                f.write_str("dstar start needs DV Gateway mode, which --exit-terminal-mode ends")
            }
        }
    }
}

impl std::error::Error for DstarStartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Identity(error) => Some(error),
            Self::Routing(error) => Some(error),
            Self::Usage
            | Self::ReflectorUnsupported
            | Self::RequiresTerminal
            | Self::ConflictingExit => None,
        }
    }
}

/// Ask for the status until it can only be newer than the change of the mode.
///
/// The first answer may still be one from before it.
async fn confirm_dstar_mode(gateway: &mut DstarGateway<EitherTransport>) -> AppResult<ModemStatus> {
    let _initial = gateway.poll_status().await?;
    let status = gateway.poll_status().await?;
    if status.mode != ModemMode::Dstar {
        return Err(format!(
            "the modem is in mode {} and not in mode D-STAR",
            status.mode
        )
        .into());
    }
    Ok(status)
}

/// Check the modem and stop it again. After a failure the connection is closed.
///
/// A signal ends the program only when the modem has stopped.
async fn check_dstar_modem(
    radio: Radio<EitherTransport>,
    config: DstarModemConfig,
    signals: &SignalRouter,
) -> AppResult<Radio<EitherTransport>> {
    let critical = match signals.begin_critical() {
        Ok(guard) => guard,
        Err(error) => {
            return finish_with_cleanup(
                Err(error.into()),
                radio.disconnect().await.map_err(Into::into),
            );
        }
    };
    let (radio, operation) = match DstarGateway::start(radio, config).await {
        Err(failed) => {
            let (radio, error) = failed.into_parts();
            (radio, Err(error.into()))
        }
        Ok(mut gateway) => {
            let status = confirm_dstar_mode(&mut gateway).await;
            match gateway.stop().await {
                Ok(stopped) => {
                    let (radio, summary) = stopped.into_parts();
                    let stopped = match summary.dropped_frames() {
                        Some(0) => Ok(()),
                        Some(count) => Err(format!("the modem lost {count} frames").into()),
                        None => Err("the modem did not say whether it lost frames".into()),
                    };
                    (Some(radio), finish_with_cleanup(status, stopped))
                }
                Err(error) => (None, finish_with_cleanup(status, Err(error.into()))),
            }
        }
    };
    let result = finish_with_cleanup(operation, critical.finish().map_err(Into::into));
    match result {
        Ok(status) => {
            let radio = radio.ok_or("the connection was lost at the end")?;
            aprintln!(
                "The D-STAR modem works. Mode: {}. Transmitting: {}. Free slots: {}.",
                status.mode,
                if status.flags.tx() { "yes" } else { "no" },
                status.dstar_space
            );
            aprintln!("The check is over. The radio stays in DV Gateway mode.");
            Ok(radio)
        }
        Err(error) => {
            let cleanup = match radio {
                Some(radio) => radio.disconnect().await.map_err(Into::into),
                None => Ok(()),
            };
            finish_with_cleanup(Err(error), cleanup)
        }
    }
}

#[cfg(test)]
mod dstar_start_tests {
    use super::parse_dstar_start;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn startup_validates_the_modem_identity_and_leaves_the_echo_off() -> TestResult {
        let config = parse_dstar_start(&["n0call"])?;
        assert_eq!(config, super::DstarModemConfig::new("N0CALL")?);
        for reflector in ["ref030c", "b:ref030c"] {
            assert!(
                matches!(
                    parse_dstar_start(&["n0call", reflector]),
                    Err(super::DstarStartError::ReflectorUnsupported)
                ),
                "a reflector would change the requested check"
            );
        }
        Ok(())
    }

    #[test]
    fn startup_rejects_invalid_identity_before_preparing_the_radio() {
        for callsign in [
            "",
            "        ",
            "N0,CALL",
            "N0\x0DCALL",
            "N0\nCALL",
            "NØCALL",
            "N0CALL   ",
        ] {
            assert!(
                parse_dstar_start(&[callsign]).is_err(),
                "invalid station identity accepted: {callsign:?}"
            );
        }
    }

    #[test]
    fn startup_rejects_bad_arguments_and_reflector() {
        for arguments in [
            &[][..],
            &["N0CALL", "REF030C", "extra"][..],
            &["N0CALL", "REF030?"][..],
        ] {
            assert!(
                parse_dstar_start(arguments).is_err(),
                "invalid startup arguments accepted: {arguments:?}"
            );
        }
    }

    #[test]
    fn identity_error_retains_the_typed_validation_failure() -> TestResult {
        let error = parse_dstar_start(&["N0\x0DCALL"])
            .err()
            .ok_or("control byte must fail identity validation")?;
        assert!(
            matches!(
                error,
                super::DstarStartError::Identity(mmdvm::dstar::DstarConfigError::InvalidByte {
                    byte: 13,
                    ..
                })
            ),
            "{error:?}"
        );
        Ok(())
    }
}

#[cfg(test)]
mod gateway_off_tests {
    use super::{
        InterruptibleMcpOperation, Signal, clear_gateway_mode_with_interrupt, run_set_gateway_off,
    };

    /// Wire pins for Menu 650 scripts below. Production offsets
    /// are registry-pinned inside `kenwood-thd75::radio::terminal_mode`.
    /// Page containing Menu 650.
    const GATEWAY_MODE_PAGE: u16 = 0x1C;
    /// Byte index of the gateway mode value within its page.
    const GATEWAY_MODE_BYTE: usize = 0xA0;
    use kenwood_thd75::Radio;
    use kenwood_thd75::protocol::programming;
    use kenwood_thd75::transport::EitherTransport;
    use kenwood_transport::MockTransport;

    type TestResult = super::AppResult<()>;

    #[derive(Debug)]
    struct RecordedMock {
        inner: MockTransport,
        writes: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    impl kenwood_transport::Transport for RecordedMock {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), kenwood_transport::TransportError> {
            self.writes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(bytes.to_vec());
            self.inner.write(bytes).await
        }

        async fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> Result<usize, kenwood_transport::TransportError> {
            self.inner.read(buffer).await
        }

        async fn close(&mut self) -> Result<(), kenwood_transport::TransportError> {
            self.inner.assert_complete();
            self.inner.close().await
        }
    }

    fn page_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [page_hi, page_lo] = page.to_be_bytes();
        let mut response = Vec::with_capacity(programming::W_RESPONSE_SIZE);
        response.extend_from_slice(&[b'W', page_hi, page_lo, 0, 0]);
        response.extend_from_slice(data);
        response
    }

    #[tokio::test]
    async fn refuses_wrong_model_before_firmware_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D74\x0D");

        let result = run_set_gateway_off(EitherTransport::Mock(mock)).await;
        let error = match result {
            Ok(()) => return Err("wrong-model gateway write unexpectedly succeeded".into()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert_eq!(
            message, "the radio is a TH-D74, not a TH-D75",
            "it says which radio answered, and nothing about programming mode"
        );
        Ok(())
    }

    #[tokio::test]
    async fn refuses_wrong_firmware_before_gateway_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.04\x0D");

        let result = run_set_gateway_off(EitherTransport::Mock(mock)).await;
        let error = match result {
            Ok(()) => return Err("wrong-firmware gateway write unexpectedly succeeded".into()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(
            message.contains("1.03 or 1.03.000 or 1.03.AZM")
                && message.contains("1.04")
                && message.contains("nothing was written"),
            "the message names the known and the found firmware: {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn already_off_disconnects_without_memory_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"GW\x0D", b"GW 0\x0D");

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn active_gateway_is_cleared_with_verified_memory_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.000\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"GW\x0D", b"GW 1\x0D");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        let original_response = page_response(GATEWAY_MODE_PAGE, &original);
        mock.expect(&read_command, &original_response);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        let modified_response = page_response(GATEWAY_MODE_PAGE, &modified);
        mock.expect(&read_command, &modified_response);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);

        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        run_set_gateway_off(RecordedMock {
            inner: mock,
            writes: writes.clone(),
        })
        .await?;
        let observed = writes.lock().map_err(|_| "write record lock poisoned")?;
        assert!(
            observed.contains(&write_command),
            "the page was not written"
        );
        assert_eq!(
            observed.last().map(Vec::as_slice),
            Some(&[programming::EXIT][..]),
            "the successful operation must complete its binary exit"
        );
        drop(observed);
        Ok(())
    }

    #[tokio::test]
    async fn azimuth_already_off_uses_mcp_read_without_gw_or_page_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.AZM\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 0;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The script has no page write and no GW, so either would fail.
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn azimuth_active_gateway_is_cleared_without_gw_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.AZM\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &modified));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_gateway_write_reports_ambiguous_partial_progress() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The page is written, and the interrupt comes while it is read back.
        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        mock.expect_hang(&read_command);

        let mut radio = Radio::new(EitherTransport::Mock(mock));
        let interrupt = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Ok(Signal::Interrupt)
        };
        let InterruptibleMcpOperation::Interrupted {
            signal: Ok(Signal::Interrupt),
            completion: Err(error),
        } = clear_gateway_mode_with_interrupt(&mut radio, interrupt).await
        else {
            return Err("interrupted gateway write lost its signal or failure outcome".into());
        };
        let message = error.to_string();
        assert!(
            error.requires_recovery()
                && message.contains("may have changed: 0x001C (read back: none)")
                && message.contains("switch the radio off and on"),
            "the message names the page and the way out: {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_gateway_read_with_unproved_boundary_requires_recovery() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect_hang(&read_command);

        let mut radio = Radio::new(EitherTransport::Mock(mock));
        let interrupt = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Ok(Signal::Interrupt)
        };
        let InterruptibleMcpOperation::Interrupted {
            signal: Ok(Signal::Interrupt),
            completion: Err(error),
        } = clear_gateway_mode_with_interrupt(&mut radio, interrupt).await
        else {
            return Err("interrupted terminal read lost its signal or failure outcome".into());
        };
        let message = error.to_string();
        assert!(
            error.requires_recovery()
                && message.contains("nothing was written")
                && message.contains("switch the radio off and on"),
            "the message says that nothing changed, and names the way out: {message}"
        );
        Ok(())
    }
}
