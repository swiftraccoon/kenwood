//! The two sessions. The second one starts only when the first succeeded and
//! the radio answered after it.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::Radio;
use kenwood_tmd750::radio::probe::McpProbeReport;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::DvGatewayMode;
use kenwood_transport::Transport;
use serde::Serialize;

use super::super::other_ports::OtherPorts;
use super::super::reconnect::{self, Backend, ReadinessVerification, SkipReason};
use super::super::{Failure, ProbeEvidence, close_transport, verification_eligibility};
use crate::capture::{CaptureTransport, Event, Recorder, TranscriptSummary};

#[cfg(test)]
mod tests;

/// The transcripts of one session and of the check after it.
pub(super) struct Captures {
    pub(super) original: Recorder<File>,
    pub(super) post_exit: Recorder<File>,
}

#[derive(Debug, Serialize)]
pub(super) struct Session {
    probe: Option<ProbeEvidence>,
    transcript: TranscriptSummary,
    open_error: Option<Failure>,
    close_error: Option<Failure>,
    synchronization_error: Option<Failure>,
    post_exit: ReadinessVerification,
}

impl Session {
    fn pending(captures: &Captures) -> Self {
        Self {
            probe: None,
            transcript: captures.original.summary(),
            open_error: None,
            close_error: None,
            synchronization_error: None,
            post_exit: ReadinessVerification::skipped(
                SkipReason::OriginalOpenFailed,
                captures.post_exit.summary(),
            ),
        }
    }

    fn synchronize(&mut self, recorder: &mut Recorder<File>) {
        if let Err(error) = recorder.synchronize()
            && self.synchronization_error.is_none()
        {
            self.synchronization_error = Some(Failure::from_error(&error));
        }
        self.transcript = recorder.summary();
    }

    async fn close(&mut self, mut transport: CaptureTransport<impl Transport, File>) {
        self.close_error = close_transport(&mut transport).await;
        let mut recorder = transport.into_recorder();
        self.synchronize(&mut recorder);
    }

    fn succeeded(&self) -> bool {
        self.probe.as_ref().is_some_and(|probe| {
            matches!(
                probe.outcome,
                super::super::Outcome::AwaitingCatVerification
            ) && matches!(probe.exit, super::super::ExitDisposition::Acknowledged)
        }) && self.transcript.complete
            && self.open_error.is_none()
            && self.close_error.is_none()
            && self.synchronization_error.is_none()
            && self.post_exit.gateway_off_evidence().is_some()
    }

    fn print(&self, number: usize) {
        if self.succeeded() {
            aprintln!(
                "Session {number}: both fixed reads, MCP exit, original close, fresh matching CAT/Gateway Off, and fresh close captured."
            );
        }
        if let Some(probe) = &self.probe
            && let super::super::Outcome::Failed { stage, error } = &probe.outcome
        {
            aeprintln!("Session {number} failed at {stage:?}: {error}");
        }
        for (label, error) in [
            ("open", &self.open_error),
            ("close", &self.close_error),
            ("capture synchronization", &self.synchronization_error),
        ] {
            if let Some(error) = error {
                aeprintln!("Session {number} {label} failed: {error}");
            }
        }
        if self.post_exit.gateway_off_evidence().is_none() {
            aeprintln!(
                "Session {number} fresh Off verification: {}.",
                self.post_exit.outcome
            );
        }
    }
}

/// A record of the journal, which is on the disk before the next open.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum JournalEvent<'a> {
    Prepared {
        scope: &'a str,
    },
    SessionFinished {
        number: usize,
        evidence: &'a Session,
    },
}

/// The sessions, for the report.
#[derive(Debug, Serialize)]
pub(super) struct Workflow {
    sessions: Vec<Session>,
    journal: TranscriptSummary,
    synchronization_error: Option<Failure>,
}

impl Workflow {
    pub(super) fn empty(journal: &Recorder<File>) -> Self {
        Self {
            sessions: Vec::new(),
            journal: journal.summary(),
            synchronization_error: None,
        }
    }

    pub(super) fn succeeded(&self) -> bool {
        self.sessions.len() == 2
            && self.sessions.iter().all(Session::succeeded)
            && self.journal.complete
            && self.synchronization_error.is_none()
    }
}

pub(super) async fn run(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    captures: [Captures; 2],
    journal: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> Workflow {
    let mut result = Workflow::empty(journal);
    for captures in captures {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let number = result.sessions.len() + 1;
        aprintln!("Read-only session {number} of 2.");
        let session = run_session(backend, endpoint, baud, captures, cancelled).await;
        session.print(number);
        journal.record(JournalEvent::SessionFinished {
            number,
            evidence: &session,
        });
        if let Err(error) = journal.synchronize() {
            result.synchronization_error = Some(Failure::from_error(&error));
        }
        result.journal = journal.summary();
        let may_continue = session.succeeded() && result.synchronization_error.is_none();
        result.sessions.push(session);
        if !may_continue {
            break;
        }
    }
    result
}

async fn run_session(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    captures: Captures,
    cancelled: &AtomicBool,
) -> Session {
    let mut result = Session::pending(&captures);
    let Captures {
        mut original,
        post_exit,
    } = captures;
    let mut others = match OtherPorts::hold(backend, endpoint, baud, &mut original) {
        Ok(others) => others,
        Err(failure) => {
            result.open_error = Some(failure);
            result.synchronize(&mut original);
            return result;
        }
    };
    original.record(Event::OpenRequested {
        path: &endpoint.path,
        baud,
    });
    result.synchronize(&mut original);
    if result.synchronization_error.is_some() || cancelled.load(Ordering::Relaxed) {
        let reason = if result.synchronization_error.is_some() {
            SkipReason::OriginalCaptureIncomplete
        } else {
            SkipReason::Cancelled
        };
        result.post_exit = ReadinessVerification::skipped(reason, post_exit.summary());
        return result;
    }
    let connection = match backend.open(endpoint, baud) {
        Ok(connection) => {
            original.record(Event::OpenCompleted);
            connection
        }
        Err(error) => {
            let failure = Failure::from_error(&error);
            original.record(Event::OpenFailed {
                error: failure.clone(),
            });
            result.open_error = Some(failure);
            result.synchronize(&mut original);
            return result;
        }
    };
    result.synchronize(&mut original);
    let mut radio = Radio::new(CaptureTransport::required(connection, original));
    if result.synchronization_error.is_some() || cancelled.load(Ordering::Relaxed) {
        result.close(radio.into_transport()).await;
        let reason = if result.synchronization_error.is_some() {
            SkipReason::OriginalCaptureIncomplete
        } else {
            SkipReason::Cancelled
        };
        result.post_exit = ReadinessVerification::skipped(reason, post_exit.summary());
        return result;
    }
    let mut core = radio.probe_mcp(|| cancelled.load(Ordering::Relaxed)).await;
    let (transport, has_ended) = others.end_if_lost(radio).await;
    if has_ended {
        core.mark_ended_elsewhere();
    }
    result.close(transport).await;
    others.close().await;
    result.post_exit = verify(
        backend, endpoint, baud, &core, &result, post_exit, cancelled,
    )
    .await;
    result.probe = Some(ProbeEvidence::from(&core));
    result
}

async fn verify(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    core: &McpProbeReport,
    result: &Session,
    post_exit: Recorder<File>,
    cancelled: &AtomicBool,
) -> ReadinessVerification {
    let eligibility = if result.synchronization_error.is_some() {
        Err(SkipReason::OriginalCaptureIncomplete)
    } else {
        verification_eligibility(
            core,
            result.close_error.as_ref(),
            &result.transcript,
            cancelled,
        )
    };
    match eligibility {
        Ok(identity) => {
            let gateway = Some(DvGatewayMode::Off);
            reconnect::verify_readiness(
                backend, endpoint, baud, identity, gateway, post_exit, cancelled,
            )
            .await
        }
        Err(reason) => ReadinessVerification::skipped(reason, post_exit.summary()),
    }
}
