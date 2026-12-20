//! `dstar probe --manage-terminal`: turns Terminal Mode on over the control
//! port, probes the modem port and restores the settings.
//!
//! Turning on and restoring are the same [`phase`] with opposite plans, each on
//! a new connection to the control port. A phase
//!
//! 1. checks the identity and the DV Gateway mode over CAT;
//! 2. compares the pages of the memory format, the profile, the interfaces and
//!    the DV Gateway with the plan and writes nothing when one differs;
//! 3. writes each changed page once and reads it back. The fsynced journal
//!    holds the old and the new page before the write goes out;
//! 4. leaves programming mode, closes the connection and checks the identity
//!    and the DV Gateway mode on new ones.
//!
//! The settings are restored after every outcome of the probe, Ctrl-C included,
//! except in three cases: step 4 failed after they were changed, the modem port
//! could not be closed, or the journal or a transcript could not be written.
//! The report then says `owed`, and the journal has the pages. Whether the
//! restored settings last over a power cycle is not checked.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::aprintln;
use kenwood_tmd750::radio::terminal::{TerminalPlan, TerminalTarget};
use kenwood_tmd750::transport::reenumeration::is_unambiguous;
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
use kenwood_transport::TransportError;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::capture::{Artifacts, CaptureKind, Failure, Recorder, save_report};
use crate::mcp::reconnect::{Backend, SystemBackend};
use crate::mcp::snapshot::Snapshot;
use crate::{AppResult, CommandError};

use super::report::{Endpoint, IdentityEvidence};
use super::{Limits, Request, finish_on_interrupt};
use admission::Endpoints;
use evidence::{
    ConnectionResult, FailureStage, IntendedPage, Problem, Restoration, WorkflowResult,
};

mod admission;
mod evidence;
mod phase;
// `run` refuses hosts other than Unix, whose files cannot be made private or
// their directory synchronized.
#[cfg(all(test, unix))]
mod tests;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Entry,
    Restore,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JournalEvent<'a> {
    Prepared {
        identity: IdentityEvidence,
        control: Endpoint,
        modem: Endpoint,
        active_pm: u8,
        gateway_before: u8,
        pages: Vec<IntendedPage<'a>>,
    },
    BeforeWrite {
        phase: Phase,
        page: IntendedPage<'a>,
    },
    ExchangeFinished {
        phase: Phase,
        evidence: &'a ConnectionResult,
    },
    Checkpoint {
        evidence: &'a WorkflowResult,
    },
}

fn record_journal(journal: &mut Recorder<File>, event: JournalEvent<'_>) -> io::Result<()> {
    journal.record(event);
    journal.synchronize()
}

struct Captures {
    entry: phase::Captures,
    probe: Recorder<File>,
    restore: phase::Captures,
}

impl Captures {
    fn reserve(
        directory: &Path,
        entry: Recorder<File>,
        cancelled: &Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let create = |name| Recorder::create(directory, name, Arc::clone(cancelled));
        Ok(Self {
            entry: phase::Captures {
                exchange: entry,
                readiness: create("entry-readiness.jsonl")?,
                verification: create("entry-verification.jsonl")?,
            },
            probe: create("modem-transcript.jsonl")?,
            restore: phase::Captures {
                exchange: create("restore-transcript.jsonl")?,
                readiness: create("restore-readiness.jsonl")?,
                verification: create("restore-verification.jsonl")?,
            },
        })
    }
}

/// Opens the modem port, if it is still the one that was selected.
struct ProbeBackend<'a, B>(&'a mut B);

impl<B: Backend> super::Backend for ProbeBackend<'_, B> {
    type Connection = B::Connection;

    fn open(&mut self, endpoint: &SerialCandidate) -> Result<Self::Connection, TransportError> {
        let candidates = self.0.enumerate()?;
        let selected =
            super::select_endpoint(&endpoint.path, candidates.clone()).map_err(|error| {
                TransportError::Open {
                    path: endpoint.path.clone(),
                    source: io::Error::other(error),
                }
            })?;
        if selected != *endpoint || !is_unambiguous(endpoint, &candidates) {
            return Err(TransportError::Open {
                path: endpoint.path.clone(),
                source: io::Error::other("modem endpoint metadata changed or became ambiguous"),
            });
        }
        self.0.open(endpoint, DEFAULT_BAUD)
    }
}

fn checkpoint(journal: &mut Recorder<File>, result: &mut WorkflowResult) -> bool {
    match record_journal(journal, JournalEvent::Checkpoint { evidence: result }) {
        Ok(()) => true,
        Err(error) => {
            result
                .problems
                .push(Problem::new(FailureStage::Journal, &error));
            if result.restoration == Restoration::Verified {
                result.restoration = Restoration::Owed;
            }
            false
        }
    }
}

async fn run_workflow(
    backend: &mut impl Backend,
    endpoints: &Endpoints,
    plan: &TerminalPlan,
    captures: Captures,
    journal: &mut Recorder<File>,
    cancelled: &AtomicBool,
    limits: Limits,
) -> WorkflowResult {
    let mut result = WorkflowResult::default();
    let prepared = record_journal(
        journal,
        JournalEvent::Prepared {
            identity: plan.identity().into(),
            control: (&endpoints.control).into(),
            modem: (&endpoints.modem).into(),
            active_pm: plan.profile().index(),
            gateway_before: plan.before().into(),
            pages: plan.replacements().iter().map(Into::into).collect(),
        },
    );
    if let Err(error) = prepared {
        result
            .problems
            .push(Problem::new(FailureStage::Journal, &error));
        return result;
    }
    let entry = phase::run(
        backend,
        phase::Request {
            endpoint: &endpoints.control,
            plan,
            phase: Phase::Entry,
            cancelled,
            limits,
        },
        captures.entry,
        journal,
    )
    .await;
    if entry.exchange.intent_recorded {
        result.restoration = Restoration::Owed;
    }
    let control_ready = entry.control_ready();
    let entry_succeeded = entry.succeeded();
    result.entry = Some(entry);
    if !checkpoint(journal, &mut result) || !control_ready {
        return result;
    }
    if entry_succeeded && !cancelled.load(Ordering::Relaxed) {
        result.probe = Some(
            super::run_workflow(
                &mut ProbeBackend(backend),
                &endpoints.modem,
                captures.probe,
                cancelled,
                limits,
            )
            .await,
        );
    }
    if !checkpoint(journal, &mut result) {
        return result;
    }
    if result
        .probe
        .as_ref()
        .is_some_and(|probe| probe.close_error.is_some())
    {
        return result;
    }
    if result.restoration == Restoration::Owed {
        match plan.restoration() {
            Err(error) => result
                .problems
                .push(Problem::new(FailureStage::Operation, &error)),
            Ok(restore) => {
                // Ctrl-C does not stop the restoration.
                let finish_required = AtomicBool::new(false);
                let restored = phase::run(
                    backend,
                    phase::Request {
                        endpoint: &endpoints.control,
                        plan: &restore,
                        phase: Phase::Restore,
                        cancelled: &finish_required,
                        limits,
                    },
                    captures.restore,
                    journal,
                )
                .await;
                if restored.succeeded() {
                    result.restoration = Restoration::Verified;
                }
                result.restore = Some(restored);
            }
        }
    }
    let _durable = checkpoint(journal, &mut result);
    result
}

#[derive(Serialize)]
struct Report<'a> {
    format_version: u8,
    operation: &'static str,
    software_version: &'static str,
    identity_assurance: &'static str,
    verification_scope: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    source_backup: &'a Path,
    control: Endpoint,
    modem: Endpoint,
    limits: Limits,
    workflow: WorkflowResult,
    signal_error: Option<Failure>,
    cancelled: bool,
}

/// Turn Terminal Mode on, probe, restore, and save the report.
///
/// The backup, the plan and both ports are checked before a file is created or
/// a port is opened. Returns an error when one of them is refused, on a host
/// other than Unix, and when the run was cancelled, is incomplete or left the
/// settings changed.
pub(super) async fn run(endpoint: &SerialCandidate, request: &Request) -> AppResult<()> {
    let _path = request.validate(Some(&endpoint.path), DEFAULT_BAUD)?;
    if !cfg!(unix) {
        return Err(CommandError(
            "managed diagnostics require private Unix files and synchronized directories"
                .to_owned(),
        )
        .into());
    }
    let control = request
        .control_port
        .as_deref()
        .ok_or("missing explicit control endpoint")?;
    let backup = request
        .backup
        .as_deref()
        .ok_or("missing completed configuration backup")?;
    let snapshot = Snapshot::load_for_usb_write(backup)?;
    let plan = TerminalPlan::new(snapshot.configuration(), TerminalTarget::ReflectorTerminal)?;
    let mut backend = SystemBackend::new();
    let endpoints = Endpoints::admit(endpoint, control, plan.route(), &backend.enumerate()?)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let Artifacts {
        directory,
        transcript,
    } = Artifacts::create(
        CaptureKind::DstarProbe,
        request.output.as_deref(),
        Arc::clone(&cancelled),
    )?;
    let captures = Captures::reserve(&directory, transcript, &cancelled)?;
    let mut journal =
        Recorder::create(&directory, "terminal-journal.jsonl", Arc::clone(&cancelled))?;
    aprintln!(
        "Managed Terminal diagnostic capture: {}. Ctrl-C stops new diagnostics; a restoration already owed still runs.",
        directory.display()
    );
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let (workflow, signal_error) = Box::pin(finish_on_interrupt(
        run_workflow(
            &mut backend,
            &endpoints,
            &plan,
            captures,
            &mut journal,
            &cancelled,
            Limits::DEFAULT,
        ),
        tokio::signal::ctrl_c(),
        &cancelled,
    ))
    .await;
    let report = Report {
        format_version: 1,
        operation: "managed_terminal_diagnostic",
        software_version: env!("CARGO_PKG_VERSION"),
        identity_assurance: "explicit_usb_roles_and_control_cat_tuple_only_not_physical_unit_continuity",
        verification_scope: "guarded_complete_page_readback_and_fresh_control_identity_gateway_not_power_cycle_persistence",
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        source_backup: backup,
        control: (&endpoints.control).into(),
        modem: (&endpoints.modem).into(),
        limits: Limits::DEFAULT,
        workflow,
        signal_error,
        cancelled: cancelled.load(Ordering::Relaxed),
    };
    let path = directory.join("report.json");
    save_report(&path, &report).map_err(super::PublicationError)?;
    aprintln!(
        "Managed diagnostic report: {}. Restoration: {:?}.",
        path.display(),
        report.workflow.restoration
    );
    if report.workflow.succeeded() && !report.cancelled && report.signal_error.is_none() {
        Ok(())
    } else {
        Err(CommandError(format!("managed diagnostic incomplete; keep {} and read its recovery journal, which names any page left changed", directory.display())).into())
    }
}
