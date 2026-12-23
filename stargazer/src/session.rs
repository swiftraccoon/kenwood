// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Records one target: links to the module, saves its transmissions, and links
//! again when the link ends.
//!
//! The [`Coordinator`](crate::control::Coordinator) does this for each target.
//! What a target did is in the [`TargetSummary`] that it returns when the
//! target has stopped.

use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use dstar_gateway::auth::AuthError;
use dstar_gateway::tokio_shell::{
    AsyncSession, Connector, Link, LinkError, LinkTarget, ShellError,
};
use dstar_gateway_core::{Event, Module, RoutingCallsign, StreamId, VoiceEndReason};
use recorder_core::Backoff;
use tokio::sync::watch;

use crate::capture::{
    CaptureCapacityError, CaptureDurationLimit, CaptureManager, CompletedRecording,
    ConcurrentCaptureLimit, EndReason, StreamOrigin,
};
use crate::config::Target;
use crate::writer::Writer;

/// Result of the work, or `None` if a stop request or the end of the control
/// channel comes first. The work is dropped then.
async fn unless_stopped<T>(
    work: impl Future<Output = T>,
    shutdown: &mut watch::Receiver<bool>,
) -> Option<T> {
    if *shutdown.borrow() {
        return None;
    }
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return None; }
            }
            result = &mut work => return Some(result),
        }
    }
}

/// What a target did from its start until it stopped.
#[derive(Debug, Default)]
pub struct TargetSummary {
    recordings_written: u64,
    failed_writes: u64,
    failed_connections: u64,
    failed_sessions: u64,
    failed_logins: u64,
    last_failure: Option<TargetFailure>,
}

impl TargetSummary {
    /// How many recordings were saved.
    #[must_use]
    pub const fn recordings_written(&self) -> u64 {
        self.recordings_written
    }
    /// How many recordings were not saved, or not completely.
    #[must_use]
    pub const fn failed_writes(&self) -> u64 {
        self.failed_writes
    }
    /// How many attempts to link failed.
    #[must_use]
    pub const fn failed_connections(&self) -> u64 {
        self.failed_connections
    }
    /// How often a session failed, did not end in time, or had more
    /// transmissions at once than the settings allow.
    #[must_use]
    pub const fn failed_sessions(&self) -> u64 {
        self.failed_sessions
    }
    /// How many `DPlus` logins failed although the reflector then accepted the
    /// link.
    #[must_use]
    pub const fn failed_logins(&self) -> u64 {
        self.failed_logins
    }
    /// The latest failure of any kind.
    #[must_use]
    pub const fn last_failure(&self) -> Option<&TargetFailure> {
        self.last_failure.as_ref()
    }

    fn record_failure(&mut self, label: &str, failure: TargetFailure) {
        match &failure {
            TargetFailure::Connect(_) => {
                self.failed_connections = self.failed_connections.saturating_add(1);
            }
            TargetFailure::Login(_) => {
                self.failed_logins = self.failed_logins.saturating_add(1);
            }
            TargetFailure::Write(_) | TargetFailure::WriterTask(_) => {
                self.failed_writes = self.failed_writes.saturating_add(1);
            }
            TargetFailure::Session(_) | TargetFailure::Capacity(_) => {
                self.failed_sessions = self.failed_sessions.saturating_add(1);
            }
        }
        tracing::warn!(target = %label, error = %failure, "failure");
        self.last_failure = Some(failure);
    }
}

/// What went wrong while a target was recorded. The target goes on.
#[derive(Debug, thiserror::Error)]
pub enum TargetFailure {
    /// No link came about, with or without a login.
    #[error(transparent)]
    Connect(#[from] LinkError),
    /// The `DPlus` login failed, but the reflector accepted the link.
    #[error("DPlus login: {0}")]
    Login(#[source] AuthError),
    /// A recording was not saved, or not completely.
    #[error(transparent)]
    Write(#[from] recorder_core::Error),
    /// The task that saves a recording panicked.
    #[error("writer task: {0}")]
    WriterTask(#[source] tokio::task::JoinError),
    /// The session failed, or was not over in time after a request to end it.
    #[error("reflector session: {0}")]
    Session(#[source] ShellError),
    /// The module had more transmissions at once than the settings allow. The
    /// link is closed and made again.
    #[error("{0}; the link is closed and made again")]
    Capacity(#[from] CaptureCapacityError),
}

async fn write_recording(
    writer: &Arc<Writer>,
    rec: CompletedRecording,
    label: &str,
    summary: &mut TargetSummary,
) {
    let writer = Arc::clone(writer);
    match tokio::task::spawn_blocking(move || writer.write(&rec)).await {
        Ok(Ok(path)) => {
            summary.recordings_written = summary.recordings_written.saturating_add(1);
            tracing::info!(path = %path.display(), "recorded");
        }
        Ok(Err(error)) => summary.record_failure(label, TargetFailure::Write(error)),
        Err(error) => summary.record_failure(label, TargetFailure::WriterTask(error)),
    }
}

/// Why [`pump_session`] returned.
enum SessionOutcome {
    /// The reflector or the network ended the link.
    Dropped,
    /// The target has to stop.
    ShutdownRequested,
    /// There were too many transmissions at once.
    CapacityReached,
}

/// Record what comes over a link until it ends, then save what is still open
/// and wait for the end of the session.
async fn pump_session(
    mut session: AsyncSession,
    mut mgr: CaptureManager,
    writer: Arc<Writer>,
    mut shutdown: watch::Receiver<bool>,
    label: &str,
    summary: &mut TargetSummary,
) -> SessionOutcome {
    let session = &mut session;
    let mgr = &mut mgr;
    let writer = &writer;
    let shutdown = &mut shutdown;
    let outcome = loop {
        if *shutdown.borrow() {
            break SessionOutcome::ShutdownRequested;
        }
        tokio::select! {
            event = session.next_event() => match event {
                None => {
                    tracing::warn!(target = %label, "the session ended");
                    break SessionOutcome::Dropped;
                }
                Some(Event::Disconnected { reason }) => {
                    tracing::warn!(target = %label, %reason, "the link ended");
                    break SessionOutcome::Dropped;
                }
                Some(Event::VoiceStart { stream_id, header, diagnostics }) => {
                    tracing::debug!(target = %label, stream = %stream_text(stream_id), "a transmission begins");
                    let diagnostics = diagnostics.iter().map(ToString::to_string).collect();
                    if let Err(error) = mgr.on_voice_start(stream_id, header, diagnostics, Utc::now()) {
                        summary.record_failure(label, TargetFailure::Capacity(error));
                        break SessionOutcome::CapacityReached;
                    }
                }
                Some(Event::VoiceFrame { stream_id, seq, frame }) => {
                    match mgr.on_voice_frame(stream_id, seq, &frame, Utc::now()) {
                        Ok(Some(rec)) => {
                            tracing::error!(
                                target = %label,
                                stream = %stream_text(stream_id),
                                frames = rec.frames.len(),
                                "a transmission is longer than max_capture_seconds; its beginning is saved, the rest is not"
                            );
                            write_recording(writer, rec, label, summary).await;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            summary.record_failure(label, TargetFailure::Capacity(error));
                            break SessionOutcome::CapacityReached;
                        }
                    }
                }
                Some(Event::VoiceEnd { stream_id, reason }) => {
                    let reason = if reason == VoiceEndReason::Eot {
                        EndReason::Eot
                    } else {
                        EndReason::Inactivity
                    };
                    if let Some(rec) = mgr.on_voice_end(stream_id, reason, Utc::now()) {
                        write_recording(writer, rec, label, summary).await;
                    }
                }
                // A link and the answer to a poll leave nothing to record.
                Some(_) => {}
            },
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { break SessionOutcome::ShutdownRequested; }
            }
        }
    };
    let end_reason = if matches!(outcome, SessionOutcome::ShutdownRequested) {
        EndReason::Shutdown
    } else {
        EndReason::Disconnect
    };
    for rec in mgr.finalize_all(end_reason, Utc::now()) {
        write_recording(writer, rec, label, summary).await;
    }
    if !matches!(outcome, SessionOutcome::Dropped)
        && let Err(error) = session.disconnect().await
    {
        summary.record_failure(label, TargetFailure::Session(error));
    }
    if let Err(error) = session.join().await {
        summary.record_failure(label, TargetFailure::Session(error));
    }
    outcome
}

/// A stream ID as the name of a recording has it.
fn stream_text(stream_id: StreamId) -> String {
    format!("{:04X}", stream_id.get())
}

/// Record a target until `shutdown` is true or its sender is gone.
///
/// That also ends an attempt to link. The open recordings are saved and the
/// link is closed before this returns.
pub(crate) async fn record_target(
    target: Target,
    callsign: RoutingCallsign,
    local_module: Module,
    capture_limit: CaptureDurationLimit,
    concurrent_capture_limit: ConcurrentCaptureLimit,
    writer: Arc<Writer>,
    mut shutdown: watch::Receiver<bool>,
) -> TargetSummary {
    let mut summary = TargetSummary::default();
    let mut backoff = Backoff::default();
    let label = target.key().to_string();
    let connector = Connector::new();
    let link_target = LinkTarget {
        protocol: target.protocol(),
        endpoint: target.endpoint().clone(),
        callsign,
        local_module,
        reflector_module: target.module(),
    };

    loop {
        if *shutdown.borrow_and_update() {
            return summary;
        }

        let Some(connection) = unless_stopped(connector.connect(&link_target), &mut shutdown).await
        else {
            return summary;
        };
        match connection {
            Err(e) => {
                summary.record_failure(&label, TargetFailure::Connect(e));
            }
            Ok(Link {
                session,
                peer,
                login,
            }) => {
                if let Some(Err(error)) = login {
                    summary.record_failure(&label, TargetFailure::Login(error));
                }
                tracing::info!(target = %label, peer = %peer, "linked");
                let connected_at = Instant::now();
                let origin = StreamOrigin::new(target.clone(), peer);
                let mgr = CaptureManager::new(origin, capture_limit, concurrent_capture_limit);

                let outcome = pump_session(
                    session,
                    mgr,
                    Arc::clone(&writer),
                    shutdown.clone(),
                    &label,
                    &mut summary,
                )
                .await;
                if matches!(outcome, SessionOutcome::ShutdownRequested) {
                    return summary;
                }
                if *shutdown.borrow_and_update() {
                    return summary;
                }

                backoff.session_ended(connected_at.elapsed());
            }
        }

        let delay = backoff.next_delay();
        tracing::debug!(
            target = %label,
            delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            "waiting before the next attempt to link"
        );
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return summary; }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn a_stop_request_or_a_closed_control_channel_ends_pending_work()
    -> Result<(), Box<dyn std::error::Error>> {
        let (sender, mut receiver) = watch::channel(false);
        assert_eq!(
            unless_stopped(async { 7 }, &mut receiver).await,
            Some(7),
            "finished work"
        );
        let limit = Duration::from_millis(100);
        let stop = async {
            tokio::task::yield_now().await;
            sender.send(true)
        };
        let (result, sent) = tokio::join!(
            tokio::time::timeout(
                limit,
                unless_stopped(std::future::pending::<()>(), &mut receiver)
            ),
            stop,
        );
        sent?;
        assert!(result?.is_none(), "a stop request while the work goes on");
        assert!(
            unless_stopped(async { 7 }, &mut receiver).await.is_none(),
            "a stop request before the work"
        );

        let (sender, mut receiver) = watch::channel(false);
        drop(sender);
        let result = tokio::time::timeout(
            limit,
            unless_stopped(std::future::pending::<()>(), &mut receiver),
        )
        .await?;
        assert!(result.is_none(), "a closed control channel");
        Ok(())
    }
}
