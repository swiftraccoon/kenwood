//! What opens and closes the connections to the radio.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use kenwood_transport::{Transport, TransportError};

use super::CLOSE_BUDGET;
use crate::transport::{Endpoint, RadioPort, SerialCandidate, discover_serial};

/// What the next connection is for. [`ControlHost::stage`] gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlStage {
    /// Commands in normal operation, as
    /// [`TmD750::connect`](crate::TmD750::connect) sends them.
    Commands,
    /// A programming session, with the wait for a steady port before it.
    Programming,
    /// Keeping another USB port of the radio open during that session. Nothing is
    /// sent on it. All these connections are open at the same time, and those of this
    /// stage are closed last.
    OtherPort,
    /// Waiting until the radio answers after that session, or after another restart.
    ReadinessAfterProgramming,
    /// The modem of Terminal Mode at another USB port of the radio, for
    /// [`TmD750::start_terminal`](crate::TmD750::start_terminal).
    Modem,
    /// Reading the identity and DV Gateway Mode before Reflector Terminal is
    /// entered.
    Preflight,
    /// Writing the settings of Reflector Terminal while Terminal Mode is on
    /// already.
    ActiveEntry,
    /// Waiting until the radio answers and the port is steady, before the old
    /// settings are put back.
    ReadinessBeforeRestore,
    /// Putting the old settings back.
    Restore,
    /// Waiting until the radio answers with the old DV Gateway Mode.
    ReadinessAfterRestore,
}

/// Why a connection was not closed properly.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CloseFailure {
    /// Closing took too long. The connection was dropped.
    #[error("the connection did not close within {budget:?}")]
    Timeout {
        /// How long it was allowed to take.
        budget: Duration,
    },
    /// Closing failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The connection is closed, but the host could not finish its own work on it,
    /// such as writing a file.
    #[error("the connection is closed, but the host did not finish its work on it: {0}")]
    Host(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Finds, opens and closes the connection for commands, and keeps the time.
///
/// [`TmD750`](crate::TmD750), the functions of [`readiness`](super) and those of
/// [`terminal`](crate::radio::terminal) send the commands. A host gives them the
/// connection.
///
/// Each connection from [`Self::open`] comes back through [`Self::close`], with two
/// exceptions. A call such as [`TmD750::connect`](crate::TmD750::connect) gives it
/// to its caller. A call that is dropped leaves it to its session, which closes it
/// without the host.
///
/// [`SystemControlHost`] uses the ports of this computer. Write your own to
/// record what goes over a port, or for tests.
pub trait ControlHost {
    /// The connection. It is not opened again after it has ended; a new one is.
    ///
    /// It borrows nothing, because a programming session runs on a task of its own.
    /// Over Bluetooth its [`Transport::uses_bluetooth`] has to say so.
    type Connection: Transport + 'static;

    /// List the serial ports, each once, without opening one.
    ///
    /// # Errors
    ///
    /// Return why they could not be listed. A wait for the port ends then.
    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError>;

    /// Open the port at `endpoint`, or connect to the paired radio there. Send
    /// nothing. `baud` is the speed of a serial port.
    ///
    /// Over Bluetooth this can take more than 20 seconds. Do not block the thread
    /// meanwhile. When the future is dropped, nothing may stay open.
    ///
    /// # Errors
    ///
    /// Return why it could not be opened. While the radio starts again, it is
    /// tried again.
    fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send;

    /// The time since a fixed moment, from a clock that is never set back.
    fn now(&self) -> Duration;

    /// Wait for `duration`. Send nothing meanwhile.
    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(duration)
    }

    /// Close and drop `connection`, and finish the host's own work on it.
    ///
    /// This closes it within [`CLOSE_BUDGET`], unless the host does something else.
    ///
    /// # Errors
    ///
    /// Return why it was not closed, or what else failed. It has to be dropped in
    /// every case.
    fn close(
        &mut self,
        connection: Self::Connection,
    ) -> impl Future<Output = Result<(), CloseFailure>> + Send {
        close_within(connection, CLOSE_BUDGET)
    }

    /// Learn what the next connection is for. This comes before anything is done
    /// for it.
    ///
    /// It does nothing unless the host does, for example to begin a new record.
    fn stage(&mut self, _stage: ControlStage) {}
}

/// Close `connection` within `budget`, and drop it in every case.
///
/// # Errors
///
/// Returns [`CloseFailure::Timeout`] when it took longer, and
/// [`CloseFailure::Transport`] when it failed.
pub async fn close_within<T: Transport>(
    mut connection: T,
    budget: Duration,
) -> Result<(), CloseFailure> {
    let result = tokio::time::timeout(budget, connection.close())
        .await
        .map_err(|_elapsed| CloseFailure::Timeout { budget })?
        .map_err(CloseFailure::Transport);
    drop(connection);
    result
}

/// A [`ControlHost`] with the serial ports and the Bluetooth of this computer.
///
/// It connects to a paired radio only with the feature `bluetooth`, on macOS and
/// Linux ([`RadioPort::connect`]).
#[derive(Debug)]
pub struct SystemControlHost {
    started: Instant,
}

impl SystemControlHost {
    /// A host whose clock starts now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for SystemControlHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlHost for SystemControlHost {
    type Connection = RadioPort;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        discover_serial()
    }

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> Result<RadioPort, TransportError> {
        RadioPort::connect(endpoint, baud).await
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }
}
