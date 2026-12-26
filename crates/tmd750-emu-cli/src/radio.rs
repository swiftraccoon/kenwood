//! The `radio` subcommand: a radio that runs its own firmware answers commands.

use std::error::Error;
use std::fmt;
use std::io::{self, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use clap::Args;
use cli_console::variables::EnvFile;
use cli_console::{aeprintln, aprintln};
use durable_file::Access;
use kenwood_transport::Transport;
use tmd750_emu::radio::{EmulatedRadio, Port, Storage};
use tmd750_emu::{EmuError, Result};
use tmd750_fw::release::Part;

use crate::firmware::FirmwareArgs;

/// Time that the radio has for its answer.
const ANSWER_TIME: Duration = Duration::from_secs(1);
/// Time without another byte after which an answer is complete. After a change
/// of the volume the radio answers the next command twice.
const QUIET_TIME: Duration = Duration::from_millis(50);

/// Arguments of `radio`.
#[derive(Debug, Args)]
pub(crate) struct RadioArgs {
    #[command(flatten)]
    firmware: FirmwareArgs,
    /// File for what the radio keeps while it is off: settings, memory channels,
    /// lists and start-up pictures. It is read if it exists, and replaced at the
    /// end; after an error it stays as it was. It can hold callsigns and
    /// passwords, and on Unix only you can read it. Without this option the radio
    /// is factory-new and forgets everything.
    #[arg(long, value_name = "FILE")]
    storage: Option<PathBuf>,
    /// CAT commands, such as FV or "SQ 0,5". Without any, each line of the
    /// standard input is one.
    #[arg(value_name = "COMMAND")]
    commands: Vec<CommandLine>,
}

/// A command for the radio, without the carriage return that ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandLine(String);

impl FromStr for CommandLine {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        if text.is_empty() || !text.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
            return Err("a command is one line of printable ASCII characters".to_owned());
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for CommandLine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Switch a radio on, send it the commands of the arguments or of the standard
/// input, and switch it off again.
pub(crate) fn run(
    args: &RadioArgs,
    env: &EnvFile,
) -> std::result::Result<(), Box<dyn Error + Send + Sync>> {
    let image = args.firmware.open(env)?.read_part(Part::Deck)?;
    let storage = args.storage.as_deref();
    if args.commands.is_empty() {
        let input = io::stdin();
        if input.is_terminal() {
            aeprintln!("One command per line. The end of the input switches the radio off.");
        }
        run_commands(&image, storage, read_commands(input.lock()))
    } else {
        run_commands(&image, storage, args.commands.iter().cloned().map(Ok))
    }
}

/// The commands of a text, one in each line that is not blank.
fn read_commands(text: impl io::BufRead) -> impl Iterator<Item = io::Result<CommandLine>> {
    text.lines().enumerate().filter_map(|(index, line)| {
        let line = match line {
            Ok(line) if line.trim().is_empty() => return None,
            Ok(line) => line,
            Err(error) => return Some(Err(error)),
        };
        Some(line.parse().map_err(|reason: String| {
            let reason = format!("line {}: {reason}", index.saturating_add(1));
            io::Error::new(io::ErrorKind::InvalidData, reason)
        }))
    })
}

/// Send a radio with this deck image the commands and print what it answers.
/// What it stores comes from the file `storage` and goes back there. The first
/// answer that cannot be printed ends the run.
fn run_commands(
    image: &[u8],
    storage: Option<&Path>,
    commands: impl Iterator<Item = io::Result<CommandLine>>,
) -> std::result::Result<(), Box<dyn Error + Send + Sync>> {
    let stored = storage.map_or_else(|| Ok(Storage::new()), read_storage)?;
    // The radio's time follows this clock. It stands still except while the radio
    // starts or answers, and then passes as fast as that can be worked out.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()?;
    let stored = runtime.block_on(async {
        let radio = EmulatedRadio::power_on_with(image, stored)?;
        converse(&radio, commands).await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(radio.power_off()?)
    })?;
    if let Some(path) = storage {
        durable_file::replace(path, stored.to_bytes(), Access::Private)?;
    }
    Ok(())
}

async fn converse(
    radio: &EmulatedRadio,
    commands: impl Iterator<Item = io::Result<CommandLine>>,
) -> std::result::Result<(), Box<dyn Error + Send + Sync>> {
    let mut connection = radio.connect(Port::PanelUsb).await?;
    for command in commands {
        let command = command?;
        let (answer, is_gone) = ask(&mut connection, &command).await;
        for line in answer.split_inclusive(|byte| *byte == b'\r') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            aprintln!("{command}: {}", line.escape_ascii());
        }
        if is_gone {
            // This fails with the reason if the radio does not start again.
            connection = radio.connect(Port::PanelUsb).await?;
            aprintln!("{command}: the radio has started again");
        } else if answer.is_empty() {
            aprintln!("{command}: no answer");
        }
        cli_console::check()?;
    }
    Ok(())
}

/// Send a command and wait for all that comes back. The second value tells
/// whether the connection has ended, as it does when the radio starts again.
async fn ask(connection: &mut impl Transport, command: &CommandLine) -> (Vec<u8>, bool) {
    let mut answer = Vec::new();
    let line = format!("{command}\r");
    if connection.write(line.as_bytes()).await.is_err() {
        return (answer, true);
    }
    let mut buffer = [0; 256];
    let mut time = ANSWER_TIME;
    loop {
        match tokio::time::timeout(time, connection.read(&mut buffer)).await {
            Ok(Ok(0) | Err(_)) => return (answer, true),
            Ok(Ok(length)) => answer.extend(buffer.iter().take(length)),
            Err(_quiet) => return (answer, false),
        }
        time = QUIET_TIME;
    }
}

/// What a radio has stored in this file, or the storage of a new radio if there
/// is no such file.
fn read_storage(path: &Path) -> Result<Storage> {
    match std::fs::read(path) {
        Ok(bytes) => Storage::from_bytes(&bytes)
            .map_err(|error| EmuError::io(path, io::Error::new(io::ErrorKind::InvalidData, error))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Storage::new()),
        Err(error) => Err(EmuError::io(path, error)),
    }
}

#[cfg(test)]
mod tests {
    use kenwood_transport::MockTransport;

    use super::*;

    type TestResult = std::result::Result<(), Box<dyn Error>>;

    #[tokio::test(start_paused = true)]
    async fn an_answer_is_all_that_comes_before_it_is_quiet() -> TestResult {
        let command = "AG 0".parse()?;
        for (delay, expected) in [
            (QUIET_TIME / 2, &b"AG 0,100\rAG 0,100\r"[..]),
            (QUIET_TIME * 2, b"AG 0,100\r"),
        ] {
            let mut radio = MockTransport::new();
            radio.expect_reads(b"AG 0\r", []);
            radio.queue_read(b"AG 0,100\r");
            radio.queue_read_delayed(b"AG 0,100\r", delay);
            radio.pend_when_empty();
            let answer = ask(&mut radio, &command).await;
            assert_eq!(answer, (expected.to_vec(), false), "after {delay:?}");
            radio.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_ended_connection_is_noticed() -> TestResult {
        let command = "SR 0".parse()?;
        let mut radio = MockTransport::new();
        radio.expect_eof(b"SR 0\r");
        assert_eq!(ask(&mut radio, &command).await, (Vec::new(), true), "ended");
        // Nothing more is scripted, so writing fails.
        assert_eq!(ask(&mut radio, &command).await, (Vec::new(), true), "gone");
        Ok(())
    }
}
