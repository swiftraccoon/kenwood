//! A computer with both USB ports of the radio, for the tests of each workflow
//! that uses programming mode.

use std::io;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::ACK;
use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_PANEL_PID};
use kenwood_transport::{MockTransport, Transport, TransportError};

use crate::mcp::reconnect::Backend;

/// The [log](WithPanel::log) of a session that is complete and of the check
/// after it.
pub(crate) const COMPLETE: [&str; 6] = [
    "open panel",
    "open selected",
    "close selected",
    "close panel",
    "open selected",
    "close selected",
];
/// What the [log](WithPanel::log) says when the panel has got the end of a
/// session.
pub(crate) const END_AT_THE_PANEL: &str = "send E\r to panel";
/// The [log](WithPanel::log) of a session whose connection fails.
pub(crate) const ENDED_AT_THE_PANEL: [&str; 5] = [
    "open panel",
    "open selected",
    END_AT_THE_PANEL,
    "close selected",
    "close panel",
];
/// The [log](WithPanel::log) of one whose connection fails when everything is
/// done and the end has been sent. The radio is checked after that.
pub(crate) const COMPLETED_AT_THE_PANEL: [&str; 7] = [
    "open panel",
    "open selected",
    END_AT_THE_PANEL,
    "close selected",
    "close panel",
    "open selected",
    "close selected",
];

type Log = Arc<Mutex<Vec<String>>>;

fn note(log: &Log, event: String) {
    if let Ok(mut log) = log.lock() {
        log.push(event);
    }
}

/// The computer of `inner`, on which the selected port is that of the main
/// unit, with the panel's port as well.
pub(crate) struct WithPanel<'a, B> {
    inner: &'a mut B,
    is_free: bool,
    log: Log,
}

impl<'a, B: Backend> WithPanel<'a, B> {
    /// `is_free` says whether the panel's port opens: no other program uses it. The
    /// radio confirms the end of a session there.
    pub(crate) fn new(inner: &'a mut B, is_free: bool) -> Self {
        Self {
            inner,
            is_free,
            log: Log::default(),
        }
    }

    /// Each open and close of a port, and each line that the panel got.
    pub(crate) fn log(&self) -> Vec<String> {
        self.log.lock().map(|log| log.clone()).unwrap_or_default()
    }

    /// The [log](Self::log) itself, for a thread that waits for something in it.
    pub(crate) fn shared_log(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.log)
    }
}

/// The panel's port.
pub(crate) fn panel() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.other-port".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    }
}

/// The failure to open a port that another program uses.
pub(crate) fn busy(port: &SerialCandidate) -> TransportError {
    TransportError::Open {
        path: port.path.clone(),
        source: io::ErrorKind::ResourceBusy.into(),
    }
}

impl<B: Backend> Backend for WithPanel<'_, B> {
    type Connection = Port<B::Connection>;

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        let port = if *endpoint != panel() {
            Port::Selected(self.inner.open(endpoint, baud)?, Arc::clone(&self.log))
        } else if self.is_free {
            let mut mock = MockTransport::new();
            mock.expect(b"E\r", &[ACK]);
            mock.pend_when_empty();
            Port::Panel(mock, Arc::clone(&self.log))
        } else {
            return Err(busy(endpoint));
        };
        note(&self.log, format!("open {}", port.name()));
        Ok(port)
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.inner.enumerate()
    }

    fn other_ports(&mut self, _endpoint: &SerialCandidate) -> Vec<SerialCandidate> {
        vec![panel()]
    }

    fn now(&self) -> Duration {
        self.inner.now()
    }

    async fn wait(&mut self, duration: Duration) {
        self.inner.wait(duration).await;
    }
}

/// An open port.
pub(crate) enum Port<C> {
    /// The one of the command.
    Selected(C, Log),
    /// The panel's.
    Panel(MockTransport, Log),
}

impl<C> Port<C> {
    const fn name(&self) -> &'static str {
        match self {
            Self::Selected(..) => "selected",
            Self::Panel(..) => "panel",
        }
    }
}

impl<C: Transport> Transport for Port<C> {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        match self {
            Self::Selected(session, _) => session.write(bytes).await,
            Self::Panel(mock, log) => {
                let line = String::from_utf8_lossy(bytes);
                note(log, format!("send {line} to panel"));
                mock.write(bytes).await
            }
        }
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        match self {
            Self::Selected(session, _) => session.read(bytes).await,
            Self::Panel(mock, _) => mock.read(bytes).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        let event = format!("close {}", self.name());
        match self {
            Self::Selected(session, log) => {
                note(log, event);
                session.close().await
            }
            Self::Panel(mock, log) => {
                note(log, event);
                mock.close().await
            }
        }
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        match self {
            Self::Selected(session, _) => session.set_baud_rate(baud),
            Self::Panel(mock, _) => mock.set_baud_rate(baud),
        }
    }
}
