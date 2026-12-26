//! Reads the standard configuration and leaves the connection open, so that the
//! caller can hold it before it is closed.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::aprintln;
use kenwood_tmd750::{DvGatewayMode, Identity, McpBackupReport, Radio};
use kenwood_transport::Transport;

use crate::capture::{CaptureTransport, Failure, TranscriptSummary};

/// What was read, and how the close and the transcript went.
pub(super) struct Observation {
    pub(super) backup: Option<McpBackupReport>,
    pub(super) close_error: Option<Failure>,
    pub(super) transcript: TranscriptSummary,
}

impl Observation {
    pub(super) fn verified_identity(&self, cancelled: &AtomicBool) -> Option<&Identity> {
        if cancelled.load(Ordering::Relaxed)
            || self.close_error.is_some()
            || !self.transcript.complete
        {
            return None;
        }
        self.backup
            .as_ref()
            .filter(|report| completed(report))?
            .identity
            .as_ref()
    }
}

fn completed(report: &McpBackupReport) -> bool {
    report.has_complete_configuration() && report.gateway_mode == Some(DvGatewayMode::Off)
}

/// A read that is over, with its open connection. Nothing more can be sent.
pub(super) struct PendingClose<T> {
    transport: CaptureTransport<T, File>,
    backup: Option<McpBackupReport>,
}

impl<T: Transport> PendingClose<T> {
    /// Whether the connection is to be held: the backup is complete, the radio has
    /// left programming mode, the transcript is on the disk and nobody cancelled.
    pub(super) fn ready_to_settle(&mut self, cancelled: &AtomicBool) -> bool {
        self.transport.synchronize().is_ok()
            && !cancelled.load(Ordering::Relaxed)
            && self.backup.as_ref().is_some_and(completed)
    }

    /// Close the connection.
    pub(super) async fn finish(self) -> Observation {
        let Self {
            mut transport,
            backup,
        } = self;
        let close_error = crate::native::close(&mut transport).await;
        let mut recorder = transport.into_recorder();
        // The summary has the failure.
        let _synchronized = recorder.synchronize();
        Observation {
            backup,
            close_error,
            transcript: recorder.summary(),
        }
    }
}

/// Read every page of the standard configuration, if DV Gateway Mode is Off.
///
/// `backup` is `None` when the transcript cannot be written or `cancelled` is
/// already set.
pub(super) async fn read<T: Transport>(
    mut transport: CaptureTransport<T, File>,
    cancelled: &AtomicBool,
) -> PendingClose<T> {
    let ready = transport.synchronize().is_ok() && !cancelled.load(Ordering::Relaxed);
    let mut radio = Radio::new_bluetooth(transport);
    let backup = if ready {
        Some(
            radio
                .backup_mcp_gateway_off_until_exit(
                    || cancelled.load(Ordering::Relaxed),
                    |progress| {
                        if progress.done == 1
                            || progress.done % 64 == 0
                            || progress.done == progress.total
                        {
                            aprintln!("Configuration pages: {}/{}.", progress.done, progress.total);
                        }
                    },
                )
                .await,
        )
    } else {
        None
    };
    PendingClose {
        transport: radio.into_transport(),
        backup,
    }
}
