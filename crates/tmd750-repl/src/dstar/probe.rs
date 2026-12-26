//! `dstar probe`: finds out whether one USB port of the radio takes CAT
//! commands or is the D-STAR modem, which speaks the MMDVM protocol.
//!
//! 1. `ID`, `FV` and `TY` go out as on any CAT connection. After their replies
//!    `GW` follows, and the identity and the DV Gateway mode are the result.
//! 2. Only when the whole `ID` was written and not one byte came back in time,
//!    `GET_VERSION` goes out on the same connection, and after a reply of MMDVM
//!    protocol 1 or 2 one `GET_STATUS`. Any other failure ends the probe.
//! 3. The connection is closed, then the report is saved.
//!
//! On firmware 1.02 in Reflector Terminal Mode the modem answers with protocol
//! 1, the description `TM-D750 RTM1.00` and a status in D-STAR mode. The
//! replies do not tell which Terminal Mode is on, for reflectors or for
//! repeaters (Menu 670), nor which radio answered. They do not name their
//! request either, so a status can be older than the probe.
//!
//! [`managed`] turns Terminal Mode on before the probe and restores it
//! afterwards, over the radio's other USB port.

use std::fs::File;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;
use cli_console::aprintln;
use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort, SerialCandidate};
use kenwood_tmd750::{Error as RadioError, Radio};
use kenwood_transport::{Transport, TransportError};
use mmdvm::probe::{ProbeError, probe_diagnostics_until};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::capture::{
    Artifacts, CaptureKind, CaptureTransport, Event, Failure, Recorder, save_report,
};
use crate::{AppResult, CommandError};
use report::{Endpoint, Outcome, Report, Stage, WorkflowResult};

mod managed;
mod report;
#[cfg(test)]
mod tests;

/// The times that a probe waits.
#[derive(Clone, Copy, Debug, Serialize)]
struct Limits {
    /// For each write of a CAT command, and again for its reply.
    cat_io_step: Duration,
    /// For `GET_VERSION`, `GET_STATUS` and their replies together.
    binary_total: Duration,
    /// For the connection to close.
    close: Duration,
}

impl Limits {
    const DEFAULT: Self = Self {
        cat_io_step: Duration::from_millis(1_500),
        binary_total: Duration::from_secs(4),
        close: Duration::from_secs(2),
    };
}

/// Ask the radio's D-STAR modem for its version and status; no modem setup.
///
/// Name the port with `--port` in front of `dstar`. It is the modem while DV
/// Gateway Mode is Terminal Mode (Menu 650) and Menu 986 selects this port.
/// When the port takes commands instead, the result is the radio's identity and
/// its DV Gateway mode. The exit code is 0 in both cases.
///
/// Without `--manage-terminal` the command changes no setting.
#[derive(Debug, Parser)]
#[command(name = "dstar probe", color = clap::ColorChoice::Never)]
pub(crate) struct Request {
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,

    /// Confirm that you checked the menus above; required.
    ///
    /// On a port that Menu 985 selects for DV and DR data, the bytes of the probe
    /// can make the radio transmit.
    #[arg(long)]
    approve_live_test: bool,

    /// Turn Terminal Mode on for the probe and restore the settings afterwards.
    ///
    /// Needs both USB ports of the radio: `--port` is the one that Menu 986
    /// selects, `--control-port` the other. Changes Menu 650 to Terminal Mode and
    /// Menu 670 to Reflector TERM Mode, nothing else. Ctrl-C ends the probe and
    /// still restores both. When the program is killed they stay changed;
    /// `terminal-journal.jsonl` in the output directory then holds the memory pages
    /// as they were. Works on macOS and Linux. Not yet tried on a radio from end to
    /// end.
    #[arg(long, requires_all = ["control_port", "backup"])]
    manage_terminal: bool,

    /// The other USB port of the radio, which takes commands during the probe.
    #[arg(long, value_name = "CONTROL_PORT", requires = "manage_terminal")]
    control_port: Option<String>,

    /// Report of a new backup. If the radio has changed since, nothing is written.
    #[arg(long, value_name = "REPORT_JSON", requires = "manage_terminal")]
    backup: Option<PathBuf>,
}

impl Request {
    /// Check the options and return the path of the port to probe.
    ///
    /// Returns `CommandError` without `--approve-live-test`, when `baud` is not
    /// `DEFAULT_BAUD`, and when `path` is `None` or empty. With
    /// `--manage-terminal`, also when `--control-port` is empty or equal to `path`,
    /// or `--backup` is empty.
    pub(crate) fn validate<'a>(
        &self,
        path: Option<&'a str>,
        baud: std::num::NonZeroU32,
    ) -> Result<&'a str, CommandError> {
        if !self.approve_live_test {
            return Err(CommandError(
                "dstar probe requires --approve-live-test; check the radio's current route first, because probe bytes on a DV or DR route can key the transmitter".to_owned(),
            ));
        }
        if baud != DEFAULT_BAUD {
            return Err(CommandError(format!(
                "dstar probe runs only at {DEFAULT_BAUD} baud; no baud fallback is attempted"
            )));
        }
        let path = path.filter(|path| !path.is_empty()).ok_or_else(|| {
            CommandError("dstar probe requires an explicit --port before dstar".to_owned())
        })?;
        if self.manage_terminal
            && (self
                .control_port
                .as_deref()
                .is_none_or(|control| control.is_empty() || control == path)
                || self
                    .backup
                    .as_deref()
                    .is_none_or(|backup| backup.as_os_str().is_empty()))
        {
            return Err(CommandError(
                "--manage-terminal requires a distinct nonempty --control-port and a nonempty --backup path".to_owned(),
            ));
        }
        Ok(path)
    }
}

/// Whether the words of the command line are `dstar probe`, in any letter case.
pub(crate) fn matches_arguments(arguments: &[String]) -> bool {
    arguments.first().is_some_and(|word| {
        word.eq_ignore_ascii_case("dstar") || word.eq_ignore_ascii_case("d-star")
    }) && arguments
        .get(1)
        .is_some_and(|word| word.eq_ignore_ascii_case("probe"))
}

/// Parse the words after `dstar probe`. A path can contain spaces.
pub(crate) fn parse(arguments: &[String]) -> Result<Request, clap::Error> {
    Request::try_parse_from(
        std::iter::once("dstar probe").chain(arguments.iter().skip(2).map(String::as_str)),
    )
}

/// The TM-D750 port with this path.
///
/// Returns `CommandError` when no port or more than one has the path, and when
/// it is not a TM-D750.
pub(crate) fn select_endpoint(
    path: &str,
    candidates: Vec<SerialCandidate>,
) -> Result<SerialCandidate, CommandError> {
    let mut matches = candidates
        .into_iter()
        .filter(|candidate| candidate.path == path);
    let selected = matches.next().filter(SerialCandidate::is_tmd750);
    match selected {
        Some(endpoint) if matches.next().is_none() => Ok(endpoint),
        _ => Err(CommandError(format!(
            "dstar probe requires one unambiguous enumerated TM-D750 USB endpoint at {path}; no substitute port was selected"
        ))),
    }
}

/// Whether `endpoint` is listed, and no other port has its USB ids.
fn is_only_port(endpoint: &SerialCandidate, candidates: &[SerialCandidate]) -> bool {
    let mut same_ids = candidates
        .iter()
        .filter(|port| port.vid == endpoint.vid && port.pid == endpoint.pid);
    same_ids.next() == Some(endpoint) && same_ids.next().is_none()
}

/// Opens the port to probe.
trait Backend {
    type Connection: Transport;

    fn open(&mut self, endpoint: &SerialCandidate) -> Result<Self::Connection, TransportError>;
}

/// Saving the report failed; the transcripts are complete.
#[derive(Debug, thiserror::Error)]
#[error("diagnostic report publication failed: {0}")]
struct PublicationError(#[source] io::Error);

struct SystemBackend;

impl Backend for SystemBackend {
    type Connection = RadioPort;

    fn open(&mut self, endpoint: &SerialCandidate) -> Result<RadioPort, TransportError> {
        RadioPort::open(&endpoint.path, DEFAULT_BAUD)
    }
}

/// Probe `endpoint` and save the report.
///
/// Returns an error when the report cannot be saved, and when the probe was
/// cancelled or got no complete answer. The capture directory stays in each
/// case.
pub(crate) async fn run(endpoint: &SerialCandidate, request: &Request) -> AppResult<()> {
    let _path = request.validate(Some(&endpoint.path), DEFAULT_BAUD)?;
    if request.manage_terminal {
        return managed::run(endpoint, request).await;
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let Artifacts {
        directory,
        transcript,
    } = Artifacts::create(
        CaptureKind::DstarProbe,
        request.output.as_deref(),
        Arc::clone(&cancelled),
    )?;
    aprintln!("D-STAR diagnostic capture: {}.", directory.display());
    aprintln!("Diagnostic queries only. Ctrl-C finishes the current bounded phase, then closes.");
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let (result, signal_error) = finish_on_interrupt(
        run_workflow(
            &mut SystemBackend,
            endpoint,
            transcript,
            &cancelled,
            Limits::DEFAULT,
        ),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    let report = Report {
        format_version: 1,
        operation: "dstar_probe",
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        endpoint: Endpoint::from(endpoint),
        limits: Limits::DEFAULT,
        result,
        signal_error,
        cancelled: cancelled.load(Ordering::Relaxed),
    };
    let path = directory.join("report.json");
    save_report(&path, &report).map_err(PublicationError)?;
    report.print();
    aprintln!("D-STAR diagnostic report: {}.", path.display());
    if report.succeeded() {
        Ok(())
    } else {
        Err(Box::new(CommandError(format!(
            "diagnostic incomplete; retain {} and its transcript",
            path.display()
        ))))
    }
}

/// Run `workflow` to its end, and set `cancelled` when `signal` comes first.
///
/// The workflow finishes the query under way and starts no other one. An error
/// of the signal listener is returned beside its result.
async fn finish_on_interrupt<F, S>(
    workflow: F,
    signal: S,
    cancelled: &AtomicBool,
) -> (F::Output, Option<Failure>)
where
    F: Future,
    S: Future<Output = io::Result<()>>,
{
    tokio::pin!(workflow);
    tokio::pin!(signal);
    tokio::select! {
        biased;
        result = &mut signal => {
            cancelled.store(true, Ordering::Relaxed);
            aprintln!(
                "Stopping diagnostic; finishing the current bounded phase before closing."
            );
            (workflow.await, result.err().as_ref().map(|error| Failure::from_error(error)))
        }
        result = &mut workflow => (result, None),
    }
}

/// Open the port, send the queries and close it once within `limits.close`.
///
/// The connection is closed after every outcome. A failure to close or to write
/// the transcript stands beside the outcome in the result.
async fn run_workflow(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    mut recorder: Recorder<File>,
    cancelled: &AtomicBool,
    limits: Limits,
) -> WorkflowResult {
    if cancelled.load(Ordering::Relaxed) {
        return finish_capture(recorder, Outcome::cancelled(), None);
    }
    recorder.record(Event::OpenRequested {
        path: &endpoint.path,
        baud: DEFAULT_BAUD,
    });
    if let Err(error) = recorder.synchronize() {
        return finish_capture(recorder, Outcome::failed(Stage::Capture, &error), None);
    }
    let connection = match backend.open(endpoint) {
        Ok(connection) => connection,
        Err(error) => {
            recorder.record(Event::OpenFailed {
                error: Failure::from_error(&error),
            });
            return finish_capture(recorder, Outcome::failed(Stage::Open, &error), None);
        }
    };
    recorder.record(Event::OpenCompleted);
    let mut transport = CaptureTransport::required(connection, recorder);
    let outcome = match transport.synchronize() {
        Ok(()) => observe(&mut transport, cancelled, limits).await,
        Err(error) => Outcome::failed(Stage::Capture, &error),
    };
    let close_error = match tokio::time::timeout(limits.close, transport.close()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(Failure::from_error(&error)),
        Err(error) => Some(Failure::from_error(&error)),
    };
    // This drops the connection before the summary is taken.
    finish_capture(transport.into_recorder(), outcome, close_error)
}

fn finish_capture(
    mut recorder: Recorder<File>,
    outcome: Outcome,
    close_error: Option<Failure>,
) -> WorkflowResult {
    let synchronization_error = recorder
        .synchronize()
        .err()
        .as_ref()
        .map(|error| Failure::from_error(error));
    WorkflowResult {
        outcome,
        close_error,
        synchronization_error,
        transcript: recorder.summary(),
    }
}

/// Send the queries that the module describes.
async fn observe<T: Transport>(
    transport: &mut CaptureTransport<T, File>,
    cancelled: &AtomicBool,
    limits: Limits,
) -> Outcome {
    if cancelled.load(Ordering::Relaxed) {
        return Outcome::cancelled();
    }
    let mut radio = Radio::new(Borrowed(transport));
    radio.set_timeout(limits.cat_io_step);
    let identity = radio.identify().await;
    if let Ok(identity) = identity {
        if cancelled.load(Ordering::Relaxed) {
            return Outcome::Cancelled {
                identity: Some((&identity).into()),
                version: None,
            };
        }
        return match radio.get_dv_gateway_mode().await {
            Ok(gateway) => Outcome::CatObserved {
                identity: (&identity).into(),
                gateway: gateway.into(),
            },
            Err(error) => Outcome::CatGatewayFailed {
                identity: (&identity).into(),
                error: Failure::from_error(&error),
            },
        };
    }
    let Err(error) = identity else {
        unreachable!("successful identity returned above")
    };
    let transport = radio.into_transport().0;
    if !matches!(
        &error,
        RadioError::Timeout {
            operation: kenwood_tmd750::TimeoutOperation::Command(kenwood_tmd750::CommandName::Id),
            ..
        }
    ) || !transport.activity().silent_first_exchange()
    {
        return Outcome::failed(Stage::CatIdentity, &error);
    }
    let cat_silence = Failure::from_error(&error);
    if let Err(error) = transport.synchronize() {
        return Outcome::failed(Stage::Capture, &error);
    }
    match probe_diagnostics_until(transport, limits.binary_total, || {
        cancelled.load(Ordering::Relaxed)
    })
    .await
    {
        Ok(response) => {
            let version = (&response.version).into();
            match response.status {
                Ok(status) => Outcome::MmdvmObserved {
                    cat_silence,
                    version,
                    status: status.into(),
                },
                Err(ProbeError::Cancelled) => Outcome::Cancelled {
                    identity: None,
                    version: Some(version),
                },
                Err(error) => Outcome::StatusFailed {
                    cat_silence,
                    version,
                    error: Failure::from_error(&error),
                },
            }
        }
        Err(ProbeError::Cancelled) => Outcome::cancelled(),
        Err(error) => Outcome::VersionFailed {
            cat_silence,
            error: Failure::from_error(&error),
        },
    }
}

/// A borrowed transport, which a `Radio` can own.
struct Borrowed<'a, T>(&'a mut T);

impl<T: Transport> Transport for Borrowed<'_, T> {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.0.write(bytes).await
    }
    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(bytes).await
    }
    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }
}
