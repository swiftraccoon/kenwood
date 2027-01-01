//! The radio's other USB port during a programming session.
//!
//! In programming mode the radio takes what comes at any of its ports for a
//! part of the transfer, so a command of another program can end it halfway.
//! Every session over USB therefore keeps the other port open meanwhile. When
//! its own connection fails, it ends programming mode there.

use std::fs::File;
use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;

use kenwood_tmd750::Radio;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_transport::{Transport, TransportError};
use serde::Serialize;

use super::close_transport;
use super::reconnect::{self, Backend};
use crate::capture::{CaptureTransport, Failure, Recorder};

#[cfg(test)]
pub(super) mod fixture;
#[cfg(test)]
mod tests;

/// Why a session does not begin: another USB port of the radio is there and
/// does not open.
#[derive(Debug, thiserror::Error)]
#[error(
    "the other USB port of the radio, {path}, has to stay open during the transfer and does not open; close the program that uses it"
)]
struct OtherPortError {
    path: String,
    source: TransportError,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum OtherPortEvent<'a> {
    OtherPortOpenRequested { path: &'a str, baud: NonZeroU32 },
    OtherPortOpenCompleted,
    OtherPortOpenFailed { error: Failure },
    LostSessionEndRequested { path: &'a str },
    LostSessionEndCompleted,
    LostSessionEndFailed { error: Failure },
}

struct Held<C: Transport> {
    path: String,
    radio: Radio<C>,
}

/// The USB ports of the radio besides the connection of the session: one, or
/// none when its cable is not connected.
pub(crate) struct OtherPorts<C: Transport>(Vec<Held<C>>);

/// Get ready for a session over `endpoint`: wait until its port stays, as
/// [`reconnect::settle_before_entry`] does, and [hold](OtherPorts::hold) the
/// others. Returns the port to open, too.
pub(super) async fn settle_and_hold<B: Backend>(
    backend: &mut B,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    recorder: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> Result<(SerialCandidate, OtherPorts<B::Connection>), Failure> {
    let settled = reconnect::settle_before_entry(backend, endpoint, recorder, cancelled)
        .await
        .map_err(|error| Failure::from_error(&error))?;
    let others = OtherPorts::hold(backend, &settled, baud, recorder)?;
    Ok((settled, others))
}

impl<C: Transport> OtherPorts<C> {
    /// No port is held.
    pub(super) const NONE: Self = Self(Vec::new());

    /// Open the USB ports of the radio besides `endpoint`, and record that.
    ///
    /// A port that has gone away since it was listed counts as not connected, as
    /// the panel's can for a moment after a start of the radio.
    pub(super) fn hold(
        backend: &mut impl Backend<Connection = C>,
        endpoint: &SerialCandidate,
        baud: NonZeroU32,
        recorder: &mut Recorder<File>,
    ) -> Result<Self, Failure> {
        let mut held = Vec::new();
        for port in backend.other_ports(endpoint) {
            recorder.record(OtherPortEvent::OtherPortOpenRequested {
                path: &port.path,
                baud,
            });
            match backend.open(&port, baud) {
                Ok(connection) => {
                    recorder.record(OtherPortEvent::OtherPortOpenCompleted);
                    held.push(Held {
                        path: port.path,
                        radio: Radio::new(connection),
                    });
                }
                Err(source) => {
                    recorder.record(OtherPortEvent::OtherPortOpenFailed {
                        error: Failure::from_error(&source),
                    });
                    if backend.other_ports(endpoint).contains(&port) {
                        let path = port.path;
                        return Err(Failure::from_error(&OtherPortError { path, source }));
                    }
                }
            }
        }
        Ok(Self(held))
    }

    /// Take the connection of a session out of `radio`. If it has failed in
    /// programming mode, end that here first, and record it with the session.
    ///
    /// Returns whether the radio has confirmed this end, too. Call it as soon as
    /// the session is over: the radio waits for a second.
    pub(super) async fn end_if_lost<T: Transport>(
        &mut self,
        radio: Radio<CaptureTransport<T, File>>,
    ) -> (CaptureTransport<T, File>, bool) {
        let is_lost = radio.has_lost_a_session();
        let mut session = radio.into_transport();
        if is_lost {
            for Held { path, radio } in &mut self.0 {
                session.record(OtherPortEvent::LostSessionEndRequested { path });
                let ended = radio.end_lost_session().await;
                session.record(match &ended {
                    Ok(()) => OtherPortEvent::LostSessionEndCompleted,
                    Err(error) => OtherPortEvent::LostSessionEndFailed {
                        error: Failure::from_error(error),
                    },
                });
                if ended.is_ok() {
                    return (session, true);
                }
            }
        }
        (session, false)
    }

    /// Close the ports. After a session they have gone away with the radio, so a
    /// failure means nothing.
    pub(super) async fn close(&mut self) {
        for held in self.0.drain(..) {
            let _failure = close_transport(&mut held.radio.into_transport()).await;
        }
    }
}
