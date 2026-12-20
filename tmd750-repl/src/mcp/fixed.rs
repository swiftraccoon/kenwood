//! The read of `mcp probe`: 40 bytes at address 8 and 255 bytes at address
//! 327681, then the end of programming mode.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_tmd750::{DvGatewayMode, McpProbeReport, Radio};
use kenwood_transport::Transport;

use crate::capture::{CaptureTransport, Failure, TranscriptSummary};

/// What the radio is asked before programming mode.
#[derive(Clone, Copy)]
pub(crate) enum Admission {
    /// Its identity.
    FixedIdentity,
    /// Its identity and DV Gateway Mode, which must be Off.
    GatewayOff,
}

/// What was read, and how the close and the transcript went.
///
/// [`Observation::verified_identity`] says whether all of it succeeded.
pub(crate) struct Observation {
    admission: Admission,
    pub(crate) probe: Option<McpProbeReport>,
    pub(crate) gateway_mode: Option<DvGatewayMode>,
    pub(crate) close_error: Option<Failure>,
    pub(crate) transcript: TranscriptSummary,
}

impl Observation {
    /// The radio, if everything succeeded and nobody cancelled.
    pub(crate) fn verified_identity(
        &self,
        cancelled: &AtomicBool,
    ) -> Option<&kenwood_tmd750::Identity> {
        if matches!(self.admission, Admission::GatewayOff)
            && self.gateway_mode != Some(DvGatewayMode::Off)
        {
            return None;
        }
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

/// Read, then close the connection.
pub(crate) async fn observe(
    transport: CaptureTransport<impl Transport, File>,
    admission: Admission,
    cancelled: &AtomicBool,
) -> Observation {
    read(transport, admission, None, cancelled)
        .await
        .finish()
        .await
}

/// A read that is over, with its open connection. Nothing more can be sent.
pub(crate) struct PendingClose<T> {
    transport: CaptureTransport<T, File>,
    admission: Admission,
    probe: Option<McpProbeReport>,
    gateway_mode: Option<DvGatewayMode>,
}

impl<T: Transport> PendingClose<T> {
    /// Whether the connection is to be held: the read is complete, the radio has
    /// left programming mode, the transcript is on the disk and nobody cancelled.
    pub(crate) fn ready_to_settle(&mut self, cancelled: &AtomicBool) -> bool {
        self.transport.synchronize().is_ok()
            && (!matches!(self.admission, Admission::GatewayOff)
                || self.gateway_mode == Some(DvGatewayMode::Off))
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
            admission,
            probe,
            gateway_mode,
        } = self;
        let close_error = super::close_transport(&mut transport).await;
        let mut recorder = transport.into_recorder();
        // The summary has the failure.
        let _synchronized = recorder.synchronize();
        Observation {
            admission,
            probe,
            gateway_mode,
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
    mut transport: CaptureTransport<T, File>,
    admission: Admission,
    first_reply_timeout: Option<Duration>,
    cancelled: &AtomicBool,
) -> PendingClose<T> {
    let ready = transport.synchronize().is_ok() && !cancelled.load(Ordering::Relaxed);
    let mut radio = Radio::new(transport);
    if let Some(timeout) = first_reply_timeout {
        radio.set_next_reply_timeout(timeout);
    }
    let (probe, gateway_mode) = if ready {
        match admission {
            Admission::FixedIdentity => (
                Some(radio.probe_mcp(|| cancelled.load(Ordering::Relaxed)).await),
                None,
            ),
            Admission::GatewayOff => {
                let observed = radio
                    .probe_mcp_gateway_off_until_exit(|| cancelled.load(Ordering::Relaxed))
                    .await;
                (Some(observed.probe), observed.gateway_mode)
            }
        }
    } else {
        (None, None)
    };
    PendingClose {
        transport: radio.into_transport(),
        admission,
        probe,
        gateway_mode,
    }
}
