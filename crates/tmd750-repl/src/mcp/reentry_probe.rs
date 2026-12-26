//! `mcp reentry-probe`: two programming sessions, one after the other, while
//! [`observer`] records which USB serial ports macOS has.
//!
//! It answers how long the port is away after a session and whether the radio
//! enters programming mode again. Each session makes the reads of `mcp probe`.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;
use cli_console::aprintln;
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate, TMD750_MAIN_PID};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::reconnect::SystemBackend;
use super::{Endpoint, Failure, finish_on_interrupt};
use crate::capture::{Artifacts, CaptureKind, Recorder, save_report};
use crate::{AppResult, CommandError};
use workflow::{Captures, Workflow};

mod observer;
#[cfg(test)]
mod tests;
mod workflow;

const SCOPE: &str = "exactly two fixed read-only MCP sessions; TM-D750 / 1.02 / K,2,1; main USB at 9600; fresh Gateway Off before entry and after each exit; reads 8..48 and 327681..327936 only; no settings writes, fill, RF, retry, or restoration";
/// How long the ports are still recorded after a session that failed.
const FAILURE_OBSERVATION: Duration = Duration::from_secs(20);

/// Enter programming mode twice, to test the USB port.
///
/// Reads 295 bytes each time and writes nothing. Records which USB serial ports
/// the computer has meanwhile. Needs macOS, the port of the main unit at 9600
/// baud and DV Gateway Mode Off (Menu 650).
#[derive(Debug, Parser)]
pub(crate) struct Request {
    /// Confirm that the radio is to enter programming mode twice; required.
    #[arg(long, required = true)]
    approve_live_test: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
}

impl Request {
    fn validate(&self, endpoint: &SerialCandidate, baud: std::num::NonZeroU32) -> AppResult<()> {
        if !self.approve_live_test {
            return Err(
                CommandError("mcp reentry-probe requires --approve-live-test".to_owned()).into(),
            );
        }
        if !endpoint.is_tmd750() || endpoint.pid != Some(TMD750_MAIN_PID) || baud != DEFAULT_BAUD {
            return Err(CommandError(
                "re-entry probe requires the pinned TM-D750 main-unit USB endpoint at 9600 baud"
                    .to_owned(),
            )
            .into());
        }
        if !cfg!(target_os = "macos") {
            return Err(CommandError(
                "this re-entry experiment requires the macOS passive serial-registry observer"
                    .to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
struct Report {
    format_version: u8,
    operation: &'static str,
    software_version: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    endpoint: Endpoint,
    scope: &'static str,
    workflow: Workflow,
    observer: observer::Summary,
    signal_error: Option<Failure>,
    cancelled: bool,
}

/// The files, which all exist before the radio is opened.
struct Reserved {
    sessions: [Captures; 2],
    journal: Recorder<File>,
    observer: Recorder<File>,
}

impl Reserved {
    fn create(
        directory: &Path,
        original: Recorder<File>,
        cancelled: &Arc<AtomicBool>,
    ) -> AppResult<Self> {
        let create = |name| Recorder::create(directory, name, Arc::clone(cancelled));
        let sessions = [
            Captures {
                original,
                post_exit: create("post-exit-transcript.jsonl")?,
            },
            Captures {
                original: create("session-2-transcript.jsonl")?,
                post_exit: create("session-2-post-exit-transcript.jsonl")?,
            },
        ];
        let mut journal = create("session-journal.jsonl")?;
        journal.record(workflow::JournalEvent::Prepared { scope: SCOPE });
        journal.synchronize()?;
        let observer = create("serial-registry.jsonl")?;
        Ok(Self {
            sessions,
            journal,
            observer,
        })
    }
}

/// Create the files, start to record the ports, and run the two sessions.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &Request,
) -> AppResult<()> {
    request.validate(endpoint, baud)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(
        CaptureKind::Mcp,
        request.output.as_deref(),
        Arc::clone(&cancelled),
    )?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    let reserved = Reserved::create(&directory, transcript, &cancelled)?;
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    aprintln!("Read-only re-entry capture: {}.", directory.display());
    aprintln!(
        "Two Gateway-Off MCP read sessions; no settings or RF commands. Initial passive observation is required before opening. Ctrl-C finishes synchronized exchanges; uncertain exchanges permit only close/drop."
    );
    let ((workflow, observer), signal_error) = finish_on_interrupt(
        run_observed(endpoint, baud, reserved, &cancelled),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    let report = Report {
        format_version: 2,
        operation: "gateway_off_reentry_probe",
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        endpoint: Endpoint {
            path: endpoint.path.clone(),
            usb_vendor_id: endpoint.vid,
            usb_product_id: endpoint.pid,
            cat_baud: baud,
        },
        scope: SCOPE,
        workflow,
        observer,
        signal_error,
        cancelled: cancelled.load(Ordering::Relaxed),
    };
    let report_path = directory.join("report.json");
    save_report(&report_path, &report).map_err(|source| super::ProbeError::Report { source })?;
    aprintln!("Read-only re-entry report: {}.", report_path.display());
    if report.workflow.succeeded()
        && report.observer.succeeded()
        && report.signal_error.is_none()
        && !report.cancelled
    {
        aprintln!("Both fixed read sessions and fresh CAT Off checks completed.");
        Ok(())
    } else {
        Err(CommandError(format!(
            "re-entry control incomplete; no automatic retry or recovery commands. Inspect {} before further radio commands",
            directory.display(),
        )).into())
    }
}

async fn run_observed(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    reserved: Reserved,
    cancelled: &Arc<AtomicBool>,
) -> (Workflow, observer::Summary) {
    let Reserved {
        sessions,
        mut journal,
        observer,
    } = reserved;
    let observer = match observer::Observer::start(observer, Arc::clone(cancelled)).await {
        Ok(observer) => observer,
        Err(summary) => return (Workflow::empty(&journal), summary),
    };
    let result = workflow::run(
        &mut SystemBackend::new(),
        endpoint,
        baud,
        sessions,
        &mut journal,
        cancelled,
    )
    .await;
    if !result.succeeded() && !cancelled.load(Ordering::Relaxed) {
        aprintln!(
            "Active commands stopped. Recording passive serial registration for 20 more seconds; no further session will start."
        );
        tokio::time::sleep(FAILURE_OBSERVATION).await;
    }
    (result, observer.stop().await)
}
