#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::io::{self, BufRead};
use std::num::NonZeroU32;
use std::path::PathBuf;

use clap::Parser;
use cli_console::logging::{Log, Logging, environment_filter};
use cli_console::signals::EndSignals;
use cli_console::{Exit, Signal, Stream, aeprintln, aprintln};
use kenwood_thd75::types::SerialInformation;
use kenwood_thd75::{LinkDiagnosis, MemoryImage};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;

use crate::app::App;
use crate::cache::StoredCopy;
use crate::event::{EventHandler, RadioCommand};
use crate::radio_task::{ConnectFailure, ConnectionRequest, RadioWorker, spawn_with_transport};
use crate::session::{Ended, Failure, RunFailure};
use crate::terminal::TerminalSession;

mod app;
mod backup;
mod cache;
mod editor;
mod event;
mod help_text;
mod journal;
#[cfg(unix)]
mod keyboard;
mod position;
mod radio_task;
mod session;
mod settings_edit;
mod terminal;
mod ui;
mod wrap;

/// Most bytes in the line that ends with Enter after Menu 650 was changed.
const GUIDANCE_INPUT_CAPACITY: u64 = 1024;

/// Printed below the options.
const AFTER_HELP: &str = "\
Press ? in the program for its pages, keys and operations.
With RUST_LOG=debug in the environment it writes a log to a new file and
prints the name of the file.";

/// Shows and controls a Kenwood TH-D75 on the whole screen of a terminal.
#[derive(Parser, Debug)]
#[command(version, after_help = AFTER_HELP)]
struct Cli {
    /// Port of the radio, such as `/dev/cu.usbmodem101` or `COM5`.
    ///
    /// Without it the program takes the radio on USB, else the paired one.
    /// On macOS and Linux a Bluetooth address selects one paired radio,
    /// such as `--port 00-11-22-33-44-55`. On Windows and Linux put
    /// `bluetooth:` before the port of a paired radio.
    #[arg(short, long, verbatim_doc_comment)]
    port: Option<String>,

    /// Speed of the USB port. Bluetooth has its own.
    #[arg(short, long, default_value = "115200")]
    baud: NonZeroU32,

    /// Wait until you turn DV Gateway off at the radio, then connect again.
    ///
    /// For a radio that is in DV Gateway mode (Menu 650) on this connection.
    #[arg(long)]
    exit_terminal_mode: bool,

    /// Show the channels and settings in a backup, without a radio.
    ///
    /// The file is only read. It has the whole memory (`.bin`), or is a
    /// `.d75` file from the microSD card of the radio.
    #[arg(
        long,
        value_name = "FILE",
        verbatim_doc_comment,
        conflicts_with_all = ["port", "baud", "exit_terminal_mode"]
    )]
    offline: Option<PathBuf>,

    /// Show how the memory differs from this backup, on page m.
    ///
    /// The file is only read. It can be used with `--offline`, too.
    #[arg(long, value_name = "FILE", verbatim_doc_comment)]
    compare: Option<PathBuf>,
}

/// Write the events that `RUST_LOG` selects to a new file, never to the
/// terminal, where they would destroy the screen.
fn start_log() -> Log {
    let log = Logging {
        stderr: None,
        file: environment_filter(),
    }
    .start(env!("CARGO_PKG_NAME"));
    log.announce(Stream::Stderr);
    log
}

fn main() -> Exit {
    cli_console::run(|cli: Cli| run(&cli))
}

fn run(cli: &Cli) -> Result<Exit, Failure> {
    let _log = start_log();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run_app(cli));
    // A port that is still being opened, or a line that nobody ends with Enter,
    // does not hold the end up.
    runtime.shutdown_background();
    result
}

/// Connect to the radio, or open the file, and show it.
async fn run_app(cli: &Cli) -> Result<Exit, Failure> {
    // From here on no signal ends the program before the radio is ready for that.
    let mut received = EndSignals::with_hangup()?;
    let signals = &mut async || received.recv().await;
    let comparison = cli.compare.as_ref().map(MemoryImage::open).transpose()?;
    if let Some(path) = &cli.offline {
        let (events, _commands) = EventHandler::new();
        let app = App::offline(path, MemoryImage::open(path)?);
        return show(app, events, None, comparison, signals).await;
    }
    let mut request = ConnectionRequest::Discover {
        port: cli.port.clone(),
        baud: cli.baud,
    };
    loop {
        let (events, commands) = EventHandler::new();
        let mut failure = match connect(request, cli.baud, &events, commands, signals).await? {
            Connection::Open {
                path,
                radio,
                worker,
            } => {
                let mut app = App::new(path, StoredCopy::for_user(radio));
                if let Some(backup) = &cli.compare {
                    app.protect_backup(backup);
                }
                app.connected = true;
                app.cmd_tx = Some(events.command_sender());
                return show(app, events, Some(worker), comparison, signals).await;
            }
            Connection::Stopped(signal) => return Ok(ended_by(signal)),
            Connection::Failed(failure) => failure,
        };
        if let Some(signal) = session::waiting(signals).await {
            aeprintln!("Error: {failure}");
            return Ok(ended_by(signal));
        }
        if !cli.exit_terminal_mode
            || failure.diagnosis != Some(LinkDiagnosis::MmdvmMode)
            || failure.release.is_some()
        {
            return Err(failure);
        }
        aprintln!("{}", failure.message);
        aprintln!("Set DV Gateway (Menu 650) to Off at the radio, then press Enter.");
        cli_console::check()?;
        let enter = tokio::task::spawn_blocking(|| read_enter(&mut io::stdin().lock()));
        let is_ready = tokio::select! {
            biased;
            signal = signals() => return Ok(ended_by(signal)),
            enter = enter => enter??,
        };
        request = match failure.take_retry_endpoint() {
            Some(endpoint) if is_ready => ConnectionRequest::Retained(endpoint),
            _ => return Err(failure),
        };
    }
}

/// What came of an attempt to connect.
enum Connection {
    /// The radio answers on this port, and the task has the connection.
    Open {
        path: String,
        radio: SerialInformation,
        worker: RadioWorker,
    },
    Failed(Box<ConnectFailure>),
    /// The signal came before the radio was asked anything.
    Stopped(Signal),
}

/// Open the connection and start the radio task. A signal stops only the first
/// step. After that it waits until the radio has answered.
async fn connect(
    request: ConnectionRequest,
    baud: NonZeroU32,
    events: &EventHandler,
    commands: mpsc::Receiver<RadioCommand>,
    signals: &mut impl AsyncFnMut() -> Signal,
) -> Result<Connection, Failure> {
    let opening = tokio::task::spawn_blocking(move || request.open());
    let opened = tokio::select! {
        biased;
        signal = signals() => return Ok(Connection::Stopped(signal)),
        opened = opening => opened?,
    };
    let (path, transport) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let failure = ConnectFailure::generic(error);
            return Ok(Connection::Failed(Box::new(failure)));
        }
    };
    let started = spawn_with_transport(&path, baud, transport, events.sender(), commands).await;
    Ok(match started {
        Ok((radio, worker)) => Connection::Open {
            path,
            radio,
            worker,
        },
        Err(failure) => Connection::Failed(failure),
    })
}

/// Wait for Enter. Returns whether the line was complete, which it is not at
/// the end of the input.
fn read_enter(input: &mut impl BufRead) -> io::Result<bool> {
    let mut line = Vec::new();
    let _bytes = io::Read::take(input, GUIDANCE_INPUT_CAPACITY + 1).read_until(b'\n', &mut line)?;
    if u64::try_from(line.len()).map_err(io::Error::other)? > GUIDANCE_INPUT_CAPACITY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the line before Enter is too long",
        ));
    }
    Ok(line.last() == Some(&b'\n'))
}

/// Show a session on the terminal, put the terminal back, and print what the
/// user has to know then.
async fn show(
    mut app: App,
    mut events: EventHandler,
    worker: Option<RadioWorker>,
    comparison: Option<MemoryImage>,
    signals: &mut impl AsyncFnMut() -> Signal,
) -> Result<Exit, Failure> {
    if let Some(backup) = comparison {
        app.compare(backup);
    }
    let has_radio = worker.is_some();
    let mut screen = TerminalSession::default();
    let open = |events: &mut EventHandler| open_screen(&mut screen, events);
    let mut ended = session::run(&mut app, &mut events, worker, open, signals).await;
    ended.failure.keyboard = events.stop_input().await.err();
    ended.failure.terminal.extend(screen.restore());
    conclude(ended, has_radio)
}

/// Prepare the terminal and begin to read its keys.
fn open_screen(
    screen: &mut TerminalSession,
    events: &mut EventHandler,
) -> Result<Terminal<CrosstermBackend<io::Stdout>>, RunFailure> {
    screen.enter().map_err(|terminal| RunFailure {
        terminal,
        ..RunFailure::default()
    })?;
    Terminal::new(CrosstermBackend::new(io::stdout()))
        .and_then(|terminal| events.start_input().map(|()| terminal))
        .map_err(|error| RunFailure {
            screen: Some(error.into()),
            ..RunFailure::default()
        })
}

/// Print what the closed screen cannot show any more.
fn conclude(ended: Ended, has_radio: bool) -> Result<Exit, Failure> {
    for note in &ended.notes {
        aprintln!("{note}");
    }
    let is_clean = ended.failure.is_empty();
    match ended.signal {
        None if is_clean => Ok(Exit::Success),
        None => Err(ended.failure.into()),
        Some(signal) => {
            if !is_clean {
                aeprintln!("Error: {}", ended.failure);
            } else if has_radio {
                aprintln!("The radio takes commands, and its reports are off.");
            }
            Ok(ended_by(signal))
        }
    }
}

/// Say why the program ends without a key, and return its exit code.
fn ended_by(signal: Signal) -> Exit {
    aprintln!("Ended by a signal: {signal}.");
    Exit::Signal(signal)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{Cli, read_enter};

    #[test]
    fn readme_commands_parse() -> Result<(), String> {
        cli_console::testing::parse_commands::<Cli>(include_str!("../README.md")).map(drop)
    }

    #[test]
    fn offline_inputs_exclude_connection_options() -> Result<(), Box<dyn std::error::Error>> {
        let inputs = [
            "thd75-tui",
            "--offline",
            "mine.bin",
            "--compare",
            "saved.d75",
        ];
        let cli = Cli::try_parse_from(inputs)?;
        assert!(
            cli.offline.is_some() && cli.compare.is_some(),
            "missing input"
        );
        for option in ["--port=COM7", "--baud=9600", "--exit-terminal-mode"] {
            assert!(
                Cli::try_parse_from(inputs.into_iter().chain([option])).is_err(),
                "offline mode accepted {option}"
            );
        }
        Ok(())
    }

    #[test]
    fn zero_baud_and_eof_cannot_start_a_connection_retry() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(
            Cli::try_parse_from(["thd75-tui", "--baud", "0"]).is_err(),
            "zero baud passed CLI validation"
        );
        let guide = |input: &[u8]| read_enter(&mut std::io::Cursor::new(input));
        assert!(!guide(b"")?, "EOF requested another connection");
        assert!(guide(b"\n")?, "a complete line must allow a retry");
        assert!(!guide(b"unfinished")?, "partial EOF line authorized retry");
        assert!(
            guide(&[b'x'; 1025]).is_err(),
            "oversized guidance input was retained"
        );
        Ok(())
    }
}
