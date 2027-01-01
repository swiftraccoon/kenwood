//! The read of `mcp probe`: 40 bytes at address 8 and 255 bytes at address
//! 327681, then the end of programming mode.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_tmd750::Radio;
use kenwood_tmd750::radio::probe::McpProbeReport;
use kenwood_transport::Transport;

use super::other_ports::OtherPorts;
use crate::capture::{CaptureTransport, Failure, TranscriptSummary};

/// What was read, and how the close and the transcript went.
///
/// [`Observation::verified_identity`] says whether all of it succeeded.
pub(crate) struct Observation {
    pub(crate) probe: Option<McpProbeReport>,
    pub(crate) close_error: Option<Failure>,
    pub(crate) transcript: TranscriptSummary,
}

impl Observation {
    /// The radio, if everything succeeded and nobody cancelled.
    pub(crate) fn verified_identity(
        &self,
        cancelled: &AtomicBool,
    ) -> Option<&kenwood_tmd750::Identity> {
        self.probe.as_ref().and_then(|probe| {
            super::verification_eligibility(
                probe,
                self.close_error.as_ref(),
                &self.transcript,
                cancelled,
            )
            .ok()
        })
    }
}

/// Read, then close the connection. If it fails in programming mode, that ends
/// at one of `others`.
pub(super) async fn observe<C: Transport>(
    transport: CaptureTransport<C, File>,
    others: &mut OtherPorts<C>,
    cancelled: &AtomicBool,
) -> Observation {
    let (radio, mut probe) = exchange(transport, None, cancelled).await;
    let (transport, has_ended) = others.end_if_lost(radio).await;
    if has_ended && let Some(probe) = &mut probe {
        probe.mark_ended_elsewhere();
    }
    PendingClose { transport, probe }.finish().await
}

/// A read that is over, with its open connection. Nothing more can be sent.
pub(crate) struct PendingClose<T> {
    transport: CaptureTransport<T, File>,
    probe: Option<McpProbeReport>,
}

impl<T: Transport> PendingClose<T> {
    /// Whether the connection is to be held: the read is complete, the radio has
    /// left programming mode, the transcript is on the disk and nobody cancelled.
    pub(crate) fn ready_to_settle(&mut self, cancelled: &AtomicBool) -> bool {
        self.transport.synchronize().is_ok()
            && self.probe.as_ref().is_some_and(|probe| {
                super::verification_eligibility(
                    probe,
                    None,
                    &self.transport.transcript_summary(),
                    cancelled,
                )
                .is_ok()
            })
    }

    /// Close the connection.
    pub(crate) async fn finish(self) -> Observation {
        let Self {
            mut transport,
            probe,
        } = self;
        let close_error = super::close_transport(&mut transport).await;
        let mut recorder = transport.into_recorder();
        // The summary has the failure.
        let _synchronized = recorder.synchronize();
        Observation {
            probe,
            close_error,
            transcript: recorder.summary(),
        }
    }
}

/// Read and leave the connection open.
///
/// `first_reply_timeout` is the time for the first reply only: over native
/// Bluetooth the radio can hold that one back.
pub(crate) async fn read<T: Transport>(
    transport: CaptureTransport<T, File>,
    first_reply_timeout: Option<Duration>,
    cancelled: &AtomicBool,
) -> PendingClose<T> {
    let (radio, probe) = exchange(transport, first_reply_timeout, cancelled).await;
    PendingClose {
        transport: radio.into_transport(),
        probe,
    }
}

async fn exchange<T: Transport>(
    mut transport: CaptureTransport<T, File>,
    first_reply_timeout: Option<Duration>,
    cancelled: &AtomicBool,
) -> (Radio<CaptureTransport<T, File>>, Option<McpProbeReport>) {
    let ready = transport.synchronize().is_ok() && !cancelled.load(Ordering::Relaxed);
    let mut radio = Radio::new(transport);
    if let Some(timeout) = first_reply_timeout {
        radio.set_next_reply_timeout(timeout);
    }
    let probe = if ready {
        Some(radio.probe_mcp(|| cancelled.load(Ordering::Relaxed)).await)
    } else {
        None
    };
    (radio, probe)
}
