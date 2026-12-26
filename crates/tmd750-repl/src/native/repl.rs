//! A session of CAT commands over native Bluetooth: a prompt, a script from
//! redirected input, or one command of the command line.
//!
//! It starts only while DV Gateway Mode is Off. Unlike over USB, a failed
//! command ends the session and closes the connection, and nothing is sent
//! again. A line that is no command ends a script; at the prompt it is reported
//! and the session goes on. A session leaves a transcript and a report, which
//! has one field for each kind of failure.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::{DvGatewayMode, Radio};
use kenwood_transport::Transport;
use kenwood_transport::bluetooth::BluetoothService;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::input::{CommandInput, Event, InputMode, SystemInput};
use super::opening::{self, Captured, History};
use super::{Backend, Endpoint, Resolved, SystemBackend, cat};
use crate::capture::{
    Artifacts, CaptureKind, CaptureTransport, Failure, Recorder, TranscriptSummary, save_report,
};
use crate::{AppResult, Command, CommandError, CommandPolicy, LoopAction};

#[cfg(test)]
mod tests;

/// Where the commands come from: stdin, or the command line.
enum Commands<I> {
    Prompt(I),
    Startup(Option<Command>),
}

enum Next {
    Command(Command),
    End(Termination),
}

impl<I: CommandInput> Commands<I> {
    fn mode(&self) -> Mode {
        match self {
            Self::Prompt(input) => match input.mode() {
                InputMode::Interactive => Mode::Interactive,
                InputMode::Batch => Mode::Batch,
            },
            Self::Startup(_) => Mode::Startup,
        }
    }

    async fn next(&mut self, cancelled: &AtomicBool) -> AppResult<Next> {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(Next::End(Termination::Interrupted));
        }
        let input = match self {
            Self::Prompt(input) => input,
            Self::Startup(command) => {
                return Ok(command
                    .take()
                    .map_or(Next::End(Termination::StartupComplete), Next::Command));
            }
        };
        loop {
            // Without this, a script of commands that need no radio would never
            // let the signal listener run.
            tokio::task::yield_now().await;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(Next::End(Termination::Interrupted));
            }
            match input.next(cancelled).await? {
                Event::Line(line) => match parse_input_command(&line) {
                    Ok(Some(command)) => return Ok(Next::Command(command)),
                    Ok(None) => {}
                    Err(error) => {
                        if input.mode() == InputMode::Batch {
                            return Err(
                                CommandError(format!("batch command rejected: {error}")).into()
                            );
                        }
                        aeprintln!("Command error: {error}");
                    }
                },
                Event::Eof => return Ok(Next::End(Termination::Eof)),
                Event::Interrupted => {
                    cancelled.store(true, Ordering::Relaxed);
                    return Ok(Next::End(Termination::Interrupted));
                }
            }
            if cancelled.load(Ordering::Relaxed) {
                return Ok(Next::End(Termination::Interrupted));
            }
        }
    }

    fn close(&mut self) -> Option<Failure> {
        match self {
            Self::Prompt(input) => input
                .close()
                .err()
                .map(|error| Failure::from_error(error.as_ref())),
            Self::Startup(_) => None,
        }
    }
}

fn parse_input_command(line: &str) -> Result<Option<Command>, crate::ParseCommandError> {
    match crate::parse_command(line)? {
        Some(Command::DstarStart(_)) => Err(CommandError(
            "dstar start is startup-only; exit this CAT session and supply it as the startup command"
                .to_owned(),
        ).into()),
        command => Ok(command),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Termination {
    StartupComplete,
    Eof,
    Quit,
    Interrupted,
    Failed,
}

/// What the session is: a prompt, a script, or one command.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Interactive,
    Batch,
    Startup,
}

impl Mode {
    fn completed(self, termination: Termination, cancelled: bool) -> bool {
        match self {
            Self::Interactive => match termination {
                Termination::Eof | Termination::Quit => !cancelled,
                Termination::Interrupted => true,
                Termination::StartupComplete | Termination::Failed => false,
            },
            Self::Batch => {
                matches!(termination, Termination::Eof | Termination::Quit) && !cancelled
            }
            Self::Startup => termination == Termination::StartupComplete && !cancelled,
        }
    }
}

#[derive(Debug, Serialize)]
struct SessionEvidence {
    identity: Option<cat::IdentityEvidence>,
    gateway_before: Option<u8>,
    commands_completed: usize,
    termination: Termination,
    operation_error: Option<Failure>,
    input_error: Option<Failure>,
    close_error: Option<Failure>,
    capture_error: Option<Failure>,
    transcript: TranscriptSummary,
}

impl SessionEvidence {
    const fn new(transcript: TranscriptSummary) -> Self {
        Self {
            identity: None,
            gateway_before: None,
            commands_completed: 0,
            termination: Termination::Failed,
            operation_error: None,
            input_error: None,
            close_error: None,
            capture_error: None,
            transcript,
        }
    }

    fn succeeded(&self) -> bool {
        self.identity.is_some()
            && self.gateway_before == Some(DvGatewayMode::Off.into())
            && self.termination != Termination::Failed
            && self.operation_error.is_none()
            && self.input_error.is_none()
            && self.close_error.is_none()
            && self.capture_error.is_none()
            && self.transcript.complete
    }
}

async fn admit(
    radio: &mut Radio<impl Transport>,
    cancelled: &AtomicBool,
    evidence: &mut SessionEvidence,
    check_output: &(impl Fn() -> AppResult<()> + Sync),
) -> AppResult<()> {
    check_output()?;
    let policy = CommandPolicy::GatewayOff(cancelled);
    policy.boundary()?;
    let identity = radio.identify().await?;
    crate::print_identity(&identity);
    evidence.identity = Some(cat::IdentityEvidence(identity));
    check_output()?;
    policy.boundary()?;
    let gateway = radio.get_dv_gateway_mode().await?;
    evidence.gateway_before = Some(gateway.into());
    if gateway != DvGatewayMode::Off {
        return Err(CommandError(format!(
            "native CAT sessions require Gateway Off; observed {gateway}. No mode change was attempted"
        ))
        .into());
    }
    policy.boundary()?;
    check_output()
}

/// Run the commands until one fails or the source ends, and give the connection
/// back.
async fn execute<T: Transport + 'static>(
    mut radio: Radio<T>,
    commands: &mut Commands<impl CommandInput>,
    cancelled: &AtomicBool,
    evidence: &mut SessionEvidence,
    check_output: &(impl Fn() -> AppResult<()> + Sync),
) -> (Radio<T>, AppResult<()>) {
    if let Err(error) = admit(&mut radio, cancelled, evidence, check_output).await {
        return (radio, Err(error));
    }
    if matches!(commands.mode(), Mode::Interactive) {
        crate::help::print_start();
    }
    loop {
        let command = match next_command(commands, cancelled, evidence, check_output).await {
            Ok(Some(command)) => command,
            Ok(None) => return (radio, Ok(())),
            Err(error) => return (radio, Err(error)),
        };
        let policy = CommandPolicy::GatewayOff(cancelled);
        let (returned, action) = crate::execute_command(radio, command, policy).await;
        radio = returned;
        match action.and_then(|action| check_output().map(|()| action)) {
            Ok(action) => {
                evidence.commands_completed += 1;
                if action == LoopAction::Quit {
                    evidence.termination = Termination::Quit;
                    return (radio, Ok(()));
                }
            }
            Err(error) => return (radio, Err(error)),
        }
    }
}

/// Take the next command from the source. `None` ends the session, for the
/// reason that `evidence` then has.
async fn next_command(
    commands: &mut Commands<impl CommandInput>,
    cancelled: &AtomicBool,
    evidence: &mut SessionEvidence,
    check_output: &(impl Fn() -> AppResult<()> + Sync),
) -> AppResult<Option<Command>> {
    check_output()?;
    match commands.next(cancelled).await {
        Ok(Next::Command(command)) => return Ok(Some(command)),
        Ok(Next::End(termination)) => evidence.termination = termination,
        Err(error) => evidence.input_error = Some(Failure::from_error(error.as_ref())),
    }
    Ok(None)
}

/// Run the commands and close the connection after every outcome.
async fn session(
    transport: CaptureTransport<impl Transport + 'static, File>,
    commands: &mut Commands<impl CommandInput>,
    cancelled: &AtomicBool,
) -> SessionEvidence {
    session_with_output(transport, commands, cancelled, &|| {
        cli_console::check().map_err(Into::into)
    })
    .await
}

async fn session_with_output(
    mut transport: CaptureTransport<impl Transport + 'static, File>,
    commands: &mut Commands<impl CommandInput>,
    cancelled: &AtomicBool,
    check_output: &(impl Fn() -> AppResult<()> + Sync),
) -> SessionEvidence {
    let mut evidence = SessionEvidence::new(transport.transcript_summary());
    let ready = transport.synchronize();
    let mut radio = Radio::new_bluetooth(transport);
    match ready {
        Ok(()) => {
            let result;
            (radio, result) =
                execute(radio, commands, cancelled, &mut evidence, check_output).await;
            if let Err(error) = result {
                evidence.operation_error = Some(Failure::from_error(error.as_ref()));
            }
        }
        Err(error) => evidence.capture_error = Some(Failure::from_error(&error)),
    }
    let mut transport = radio.into_transport();
    evidence.close_error = super::close(&mut transport).await;
    let mut recorder = transport.into_recorder();
    if let Err(error) = recorder.synchronize() {
        evidence.capture_error = Some(Failure::from_error(&error));
    }
    evidence.transcript = recorder.summary();
    evidence
}

#[derive(Debug, Serialize)]
struct Outcome {
    opening: History,
    endpoint: Option<Resolved>,
    session: Option<SessionEvidence>,
}

async fn run_selected(
    backend: &mut impl Backend,
    endpoint: &Endpoint,
    recorder: Recorder<File>,
    commands: &mut Commands<impl CommandInput>,
    cancelled: &AtomicBool,
) -> Outcome {
    let selected = opening::open_selected(
        backend,
        endpoint,
        BluetoothService::SerialPort,
        recorder,
        cancelled,
    )
    .await;
    let mut outcome = Outcome {
        opening: selected.history,
        endpoint: None,
        session: None,
    };
    if let Some(Captured {
        transport,
        resolved,
        channel: _,
    }) = selected.opened
    {
        aprintln!(
            "Native Bluetooth: {}, RFCOMM channel {}.",
            resolved.address,
            resolved.rfcomm_channel
        );
        outcome.endpoint = Some(resolved);
        outcome.session = Some(session(transport, commands, cancelled).await);
    }
    outcome
}

#[derive(Serialize)]
struct Report<'a> {
    format_version: u8,
    operation: &'static str,
    mode: Mode,
    transport: &'static str,
    requested_address: &'a str,
    helper_executable: Option<&'a Path>,
    started_at_utc: String,
    finished_at_utc: String,
    outcome: Outcome,
    input_close_error: Option<Failure>,
    output_error: Option<Failure>,
    signal_error: Option<Failure>,
    cancelled: bool,
}

impl Report<'_> {
    fn succeeded(&self) -> bool {
        self.outcome.opening.succeeded()
            && self.outcome.session.as_ref().is_some_and(|session| {
                session.succeeded() && self.mode.completed(session.termination, self.cancelled)
            })
            && self.input_close_error.is_none()
            && self.output_error.is_none()
            && self.signal_error.is_none()
    }

    fn print_errors(&self) {
        for attempt in &self.outcome.opening.attempts {
            if let Some(error) = &attempt.error {
                aeprintln!("Native opening attempt {}: {error}", attempt.number);
            }
            if let Some(error) = &attempt.interruption {
                aeprintln!("Native opening interrupted: {error}");
            }
        }
        let session_errors = self
            .outcome
            .session
            .as_ref()
            .into_iter()
            .flat_map(|session| {
                [
                    ("CAT operation", &session.operation_error),
                    ("Command input", &session.input_error),
                    ("Radio close", &session.close_error),
                    ("Session capture", &session.capture_error),
                ]
            });
        for (phase, error) in [
            ("Opening retry", &self.outcome.opening.retry_error),
            ("Opening capture", &self.outcome.opening.capture_error),
            ("Input close", &self.input_close_error),
            ("Command output", &self.output_error),
            ("Signal handler", &self.signal_error),
        ]
        .into_iter()
        .chain(session_errors)
        {
            if let Some(error) = error {
                aeprintln!("{phase}: {error}");
            }
        }
    }
}

fn output_failure() -> Option<Failure> {
    cli_console::check()
        .err()
        .map(|error| Failure::from_error(&error))
}

/// Run `command`, or a session when there is none, and save the report.
pub(crate) async fn run(endpoint: &Endpoint, command: Option<Command>) -> AppResult<()> {
    if !cfg!(target_os = "macos") {
        return Err(CommandError(
            "native Bluetooth is currently available only on macOS".to_owned(),
        )
        .into());
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(CaptureKind::NativeBluetooth, None, Arc::clone(&cancelled))?;
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let mut commands = match command {
        Some(command) => Commands::Startup(Some(command)),
        None => Commands::Prompt(SystemInput::new()?),
    };
    let mode = commands.mode();
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    aprintln!(
        "Native Bluetooth capture: {}. CAT failures close the session; commands are not retried.",
        directory.display()
    );
    if cli_console::check().is_err() {
        cancelled.store(true, Ordering::Relaxed);
    }
    let (outcome, signal_error) = crate::mcp::finish_on_interrupt(
        run_selected(
            &mut SystemBackend,
            endpoint,
            transcript,
            &mut commands,
            &cancelled,
        ),
        crate::watch::session_interrupt(),
        &cancelled,
    )
    .await;
    let input_close_error = commands.close();
    let mut report = Report {
        format_version: 1,
        operation: "cat_session",
        mode,
        transport: "native_bluetooth",
        requested_address: endpoint.address.as_str(),
        helper_executable: endpoint.helper.as_deref(),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        outcome,
        input_close_error,
        output_error: output_failure(),
        signal_error,
        cancelled: cancelled.load(Ordering::Relaxed),
    };
    report.print_errors();
    let report_path = directory.join("report.json");
    aprintln!("Native CAT report: {}.", report_path.display());
    // The lines above may have failed to print, too.
    report.output_error = output_failure();
    save_report(&report_path, &report).map_err(|error| {
        CommandError(format!(
            "native CAT report publication failed: {error}; retain {}",
            directory.display()
        ))
    })?;
    if report.succeeded() {
        Ok(())
    } else {
        Err(CommandError(format!(
            "native CAT session incomplete; retain {}",
            directory.display()
        ))
        .into())
    }
}
