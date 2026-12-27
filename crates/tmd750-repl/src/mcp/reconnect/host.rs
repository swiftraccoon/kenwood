//! Hosts for the library's checks that write every list of ports, wait and open
//! to a transcript, before they run.
//!
//! When the transcript cannot be written, the next list or open fails with
//! [`TransportError::Write`], and `capture_refused` says that the transcript
//! was the cause.

use std::fs::File;
use std::io;
use std::time::Duration;

use kenwood_tmd750::radio::readiness::{CLOSE_BUDGET, CloseFailure, ControlHost};
use kenwood_tmd750::transport::{Endpoint, SerialCandidate};
use kenwood_transport::{Transport, TransportError};

use super::{Backend, LifecycleEvent, milliseconds, observed_candidates};
use crate::capture::{CaptureTransport, Failure, Recorder};

/// List the ports and record those that belong to a TM-D750 or to `pinned`.
fn record_enumeration(
    backend: &mut impl Backend,
    pinned: &SerialCandidate,
    recorder: &mut Recorder<File>,
    capture_refused: &mut bool,
) -> Result<Vec<SerialCandidate>, TransportError> {
    recorder.record(LifecycleEvent::EnumerationRequested);
    require_complete(recorder, capture_refused)?;
    match backend.enumerate() {
        Ok(candidates) => {
            recorder.record(LifecycleEvent::EnumerationCompleted {
                candidates: &observed_candidates(pinned, &candidates),
            });
            require_complete(recorder, capture_refused)?;
            Ok(candidates)
        }
        Err(error) => {
            recorder.record(LifecycleEvent::EnumerationFailed {
                error: Failure::from_error(&error),
            });
            Err(error)
        }
    }
}

/// Wait for `duration` and record it.
async fn record_wait(
    backend: &mut impl Backend,
    recorder: &mut Recorder<File>,
    duration: Duration,
) {
    recorder.record(LifecycleEvent::WaitRequested {
        milliseconds: milliseconds(duration),
    });
    backend.wait(duration).await;
    recorder.record(LifecycleEvent::WaitCompleted);
}

fn require_complete(
    recorder: &Recorder<File>,
    capture_refused: &mut bool,
) -> Result<(), TransportError> {
    recorder.ensure_complete().map_err(|error| {
        *capture_refused = true;
        TransportError::Write(error)
    })
}

/// The error for an `endpoint` that a host does not open.
fn not_opened(endpoint: &Endpoint, reason: &str) -> TransportError {
    TransportError::Open {
        path: endpoint.name().to_owned(),
        source: io::Error::other(reason),
    }
}

/// The host of the wait before programming mode. It opens no port.
pub(super) struct SettleHost<'a, B> {
    backend: &'a mut B,
    pinned: &'a SerialCandidate,
    recorder: &'a mut Recorder<File>,
    capture_refused: bool,
}

impl<'a, B> SettleHost<'a, B> {
    /// A host that waits for `pinned` and records it.
    pub(super) const fn new(
        backend: &'a mut B,
        pinned: &'a SerialCandidate,
        recorder: &'a mut Recorder<File>,
    ) -> Self {
        Self {
            backend,
            pinned,
            recorder,
            capture_refused: false,
        }
    }

    /// Whether the transcript could not be written.
    pub(super) const fn capture_refused(&self) -> bool {
        self.capture_refused
    }
}

impl<B: Backend> ControlHost for SettleHost<'_, B> {
    type Connection = B::Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        record_enumeration(
            self.backend,
            self.pinned,
            self.recorder,
            &mut self.capture_refused,
        )
    }

    fn open(
        &mut self,
        endpoint: &Endpoint,
        _baud: std::num::NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send {
        std::future::ready(Err(not_opened(
            endpoint,
            "a settle wait opens no connection",
        )))
    }

    fn now(&self) -> Duration {
        self.backend.now()
    }

    async fn wait(&mut self, duration: Duration) {
        record_wait(self.backend, self.recorder, duration).await;
    }
}

/// The host of the check after programming mode.
///
/// An open connection has the transcript, and [`ControlHost::close`] takes it
/// back. When it cannot be written then, the close fails with
/// [`CloseFailure::Host`].
pub(super) struct RecordingHost<'a, B> {
    backend: &'a mut B,
    pinned: SerialCandidate,
    recorder: Option<Recorder<File>>,
    capture_refused: bool,
}

impl<'a, B> RecordingHost<'a, B> {
    /// A host that checks `pinned` and records it.
    pub(super) fn new(
        backend: &'a mut B,
        pinned: &SerialCandidate,
        recorder: Recorder<File>,
    ) -> Self {
        Self {
            backend,
            pinned: pinned.clone(),
            recorder: Some(recorder),
            capture_refused: false,
        }
    }

    /// Whether the transcript could not be written.
    pub(super) const fn capture_refused(&self) -> bool {
        self.capture_refused
    }

    /// The transcript, or `None` while a connection has it.
    pub(super) fn into_recorder(self) -> Option<Recorder<File>> {
        self.recorder
    }
}

impl<B: Backend> RecordingHost<'_, B> {
    /// Open the serial port `endpoint` and record that.
    fn open_recorded(
        &mut self,
        endpoint: &Endpoint,
        baud: std::num::NonZeroU32,
    ) -> Result<CaptureTransport<B::Connection, File>, TransportError> {
        let port = endpoint
            .serial()
            .ok_or_else(|| not_opened(endpoint, "this check opens serial ports only"))?;
        let recorder = self.recorder.as_mut().ok_or_else(transcript_held)?;
        recorder.record(LifecycleEvent::OpenRequested {
            path: &port.path,
            baud,
        });
        require_complete(recorder, &mut self.capture_refused)?;
        match self.backend.open(port, baud) {
            Ok(connection) => {
                recorder.record(LifecycleEvent::OpenCompleted);
                let recorder = self.recorder.take().ok_or_else(transcript_held)?;
                Ok(CaptureTransport::required(connection, recorder))
            }
            Err(error) => {
                recorder.record(LifecycleEvent::OpenFailed {
                    error: Failure::from_error(&error),
                });
                Err(error)
            }
        }
    }
}

/// The error for a call while a connection is open.
fn transcript_held() -> TransportError {
    TransportError::Write(io::Error::other(
        "the transcript is held by an open connection",
    ))
}

impl<B: Backend> ControlHost for RecordingHost<'_, B> {
    type Connection = CaptureTransport<B::Connection, File>;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let recorder = self.recorder.as_mut().ok_or_else(transcript_held)?;
        record_enumeration(
            self.backend,
            &self.pinned,
            recorder,
            &mut self.capture_refused,
        )
    }

    fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: std::num::NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send {
        std::future::ready(self.open_recorded(endpoint, baud))
    }

    fn now(&self) -> Duration {
        self.backend.now()
    }

    async fn wait(&mut self, duration: Duration) {
        match self.recorder.as_mut() {
            Some(recorder) => record_wait(self.backend, recorder, duration).await,
            None => self.backend.wait(duration).await,
        }
    }

    async fn close(&mut self, mut connection: Self::Connection) -> Result<(), CloseFailure> {
        let closed = match tokio::time::timeout(CLOSE_BUDGET, connection.close()).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(CloseFailure::Transport(error)),
            Err(_elapsed) => Err(CloseFailure::Timeout {
                budget: CLOSE_BUDGET,
            }),
        };
        let mut recorder = connection.into_recorder();
        let synchronized = recorder.synchronize();
        self.recorder = Some(recorder);
        closed?;
        synchronized.map_err(|error| CloseFailure::Host(Box::new(error)))
    }
}
