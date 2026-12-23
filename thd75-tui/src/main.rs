#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::io::{self, BufRead};
use std::num::NonZeroU32;
use std::path::PathBuf;

use clap::Parser;
use cli_console::logging::{Log, Logging, environment_filter};
use cli_console::{Exit, Stream, aprintln};
use kenwood_thd75::{LinkDiagnosis, MemoryImage};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::App;

mod app;
mod backup;
mod cache;
mod editor;
mod event;
mod help_text;
mod journal;
mod position;
mod radio_task;
mod settings_edit;
mod terminal;
mod ui;

/// Most bytes in the line that ends with Enter after Menu 650 was changed.
const GUIDANCE_INPUT_CAPACITY: u64 = 1024;

/// Why the program ends without a result.
type Failure = Box<dyn std::error::Error + Send + Sync>;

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

/// How a session ended.
#[derive(Debug)]
enum RunOutcome {
    Quit,
    ConnectFailed(Box<radio_task::ConnectFailure>),
}

/// Everything that failed until the end of a session. No failure hides
/// another one.
#[derive(Debug, Default)]
struct RunFailure {
    operation: Option<Failure>,
    keyboard: Option<event::KeyboardPanicked>,
    radio: Option<radio_task::WorkerCompletion>,
    join: Option<tokio::task::JoinError>,
    terminal: Vec<terminal::TerminalError>,
}
impl RunFailure {
    fn is_empty(&self) -> bool {
        self.operation.is_none()
            && self.keyboard.is_none()
            && self.radio.is_none()
            && self.join.is_none()
            && self.terminal.is_empty()
    }
}
/// One line for each part that failed.
impl std::fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut lines = Vec::new();
        if let Some(error) = &self.operation {
            lines.push(format!("The screen failed: {error}"));
        }
        if let Some(error) = &self.keyboard {
            lines.push(error.to_string());
        }
        if let Some(error) = &self.radio {
            lines.push(error.to_string());
        }
        if let Some(error) = &self.join {
            lines.push(format!("The connection to the radio failed: {error}"));
        }
        lines.extend(self.terminal.iter().map(ToString::to_string));
        formatter.write_str(&lines.join("\n"))
    }
}
impl std::error::Error for RunFailure {}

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

fn run(cli: &Cli) -> Result<(), Failure> {
    let _log = start_log();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let mut retry = None;
    loop {
        match runtime.block_on(run_app(cli, retry.take()))? {
            RunOutcome::Quit => return Ok(()),
            RunOutcome::ConnectFailed(mut failure) => {
                if cli.exit_terminal_mode
                    && failure.diagnosis == Some(LinkDiagnosis::MmdvmMode)
                    && failure.release.is_none()
                    && guide_terminal_mode_exit(&failure.message, &mut io::stdin().lock())?
                {
                    retry = failure.take_retry_endpoint();
                    if retry.is_some() {
                        continue;
                    }
                }
                return Err(failure);
            }
        }
    }
}

/// Ask the user to change Menu 650. Returns whether to connect again: only
/// after a complete line, and not at the end of the input.
fn guide_terminal_mode_exit(message: &str, input: &mut impl BufRead) -> io::Result<bool> {
    aprintln!("{message}");
    aprintln!("Set DV Gateway (Menu 650) to Off at the radio, then press Enter.");
    cli_console::check().map_err(io::Error::other)?;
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

fn apply_ui_message(app: &mut App, message: app::Message) -> io::Result<bool> {
    match message {
        app::Message::TerminalFailure(error) => Err(error),
        message => Ok(app.update(message)),
    }
}

async fn run_app(cli: &Cli, retry: Option<radio_task::Endpoint>) -> Result<RunOutcome, Failure> {
    let comparison = cli.compare.as_ref().map(MemoryImage::open).transpose()?;
    let (events, commands) = event::EventHandler::new();
    if let Some(path) = &cli.offline {
        let app = App::offline(path, MemoryImage::open(path)?);
        return Ok(run_dashboard(app, events, None, comparison).await?);
    }
    let request = retry.map_or_else(
        || radio_task::ConnectionRequest::Discover {
            port: cli.port.clone(),
            baud: cli.baud,
        },
        radio_task::ConnectionRequest::Retained,
    );
    let baud = cli.baud;
    let (path, transport) = match tokio::task::spawn_blocking(move || request.open()).await {
        Ok(Ok(transport)) => transport,
        Ok(Err(error)) => {
            return Ok(RunOutcome::ConnectFailed(Box::new(
                radio_task::ConnectFailure::generic(error),
            )));
        }
        Err(error) => {
            return Err(Box::new(RunFailure {
                join: Some(error),
                ..RunFailure::default()
            }));
        }
    };
    let (path, worker) =
        match radio_task::spawn_with_transport(path, baud, transport, events.sender(), commands)
            .await
        {
            Ok(connected) => connected,
            Err(error) => return Ok(RunOutcome::ConnectFailed(error)),
        };
    let mut app = App::new(path);
    if let Some(backup) = &cli.compare {
        app.protect_backup(backup);
    }
    app.connected = true;
    app.cmd_tx = Some(events.command_sender());
    Ok(run_dashboard(app, events, Some(worker), comparison).await?)
}

async fn run_dashboard(
    mut app: App,
    mut events: event::EventHandler,
    worker: Option<radio_task::RadioWorker>,
    comparison: Option<MemoryImage>,
) -> Result<RunOutcome, Box<RunFailure>> {
    if let Some(backup) = comparison {
        app.compare(backup);
    }
    let mut failure = RunFailure::default();
    let mut session = terminal::TerminalSession::default();
    match session.enter() {
        Ok(()) => {
            let result = async {
                let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
                events.start_input()?;
                let _frame = terminal.draw(|frame| ui::render(&app, frame))?;
                loop {
                    let redraw = apply_ui_message(&mut app, events.next().await)?;
                    if app.should_quit
                        || worker
                            .as_ref()
                            .is_some_and(radio_task::RadioWorker::is_finished)
                    {
                        break;
                    }
                    if redraw {
                        let _frame = terminal.draw(|frame| ui::render(&app, frame))?;
                    }
                }
                Ok::<(), io::Error>(())
            }
            .await;
            failure.operation = result.err().map(|error| -> Failure { Box::new(error) });
        }
        Err(errors) => failure.terminal = errors,
    }
    if let Some(worker) = &worker {
        worker.request_stop();
    }
    failure.keyboard = events.shutdown().err();
    if let Some(mut worker) = worker {
        match worker.shutdown().await {
            Ok(completion) if !completion.is_clean() => failure.radio = Some(completion),
            Ok(_) => {}
            Err(error) => failure.join = Some(error),
        }
    }
    failure.terminal.extend(session.restore());
    if failure.is_empty() {
        Ok(RunOutcome::Quit)
    } else {
        Err(Box::new(failure))
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use tempfile as _;

    use super::{Cli, apply_ui_message, guide_terminal_mode_exit};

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
    fn terminal_input_failure_is_a_session_error() -> Result<(), Box<dyn std::error::Error>> {
        let mut app = crate::app::App::with_cache_path(String::new(), None);
        let result = apply_ui_message(
            &mut app,
            crate::app::Message::TerminalFailure(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "keyboard detached",
            )),
        );
        let Err(error) = result else {
            return Err("terminal failure became successful quit".into());
        };
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        assert!(error.to_string().contains("keyboard detached"));
        Ok(())
    }
    #[test]
    fn zero_baud_and_eof_cannot_start_a_connection_retry() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(
            Cli::try_parse_from(["thd75-tui", "--baud", "0"]).is_err(),
            "zero baud passed CLI validation"
        );
        let guide = |input: &[u8]| {
            guide_terminal_mode_exit("Terminal mode", &mut std::io::Cursor::new(input))
        };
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
