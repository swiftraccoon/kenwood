//! The modem of a station, whatever its connection is.

use std::future;
use std::pin::Pin;
use std::time::Duration;

use kenwood_transport::{Loan, StreamAdapter, Transport, lend};
use mmdvm::dstar::{DstarError, DstarEvent, DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration, ShellError};
use tokio::time::timeout;

use crate::calls::Part;
use crate::{StationCallsign, StationError};

/// How long a connection may take to close.
const CLOSE_LIMIT: Duration = Duration::from_secs(5);

pub(crate) type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A modem in D-STAR.
pub(crate) trait Modem: Send {
    /// Wait for what the radio does, half a second at most. Nothing is lost when
    /// the future is dropped.
    fn next_event(&mut self) -> BoxedFuture<'_, Result<Option<DstarEvent>, DstarError>>;

    /// Hand the modem a part of a call.
    fn send(&mut self, part: Part) -> BoxedFuture<'_, Result<(), DstarError>>;

    /// End the task of the modem, and close its connection.
    fn close(self: Box<Self>) -> BoxedFuture<'static, Result<(), StationError>>;
}

/// Closes the connection of a modem whose task has ended.
type Close = BoxedFuture<'static, Result<(), StationError>>;

struct Running<S> {
    modem: DstarModem<S>,
    close: Close,
}

impl<S: mmdvm::Transport + 'static> Modem for Running<S> {
    fn next_event(&mut self) -> BoxedFuture<'_, Result<Option<DstarEvent>, DstarError>> {
        Box::pin(self.modem.next_event())
    }

    fn send(&mut self, part: Part) -> BoxedFuture<'_, Result<(), DstarError>> {
        Box::pin(async move {
            match part {
                Part::Header(header) => self.modem.send_header(&header).await,
                Part::Voice(_number, frame) => self.modem.send_voice(&frame).await,
                Part::End(_number) => self.modem.send_eot().await,
            }
        })
    }

    fn close(self: Box<Self>) -> BoxedFuture<'static, Result<(), StationError>> {
        Box::pin(end(self.modem.into_modem(), self.close))
    }
}

/// The modem that the program has started. Its stream is dropped at the end.
pub(crate) fn own<S: mmdvm::Transport + 'static>(modem: DstarModem<S>) -> Box<dyn Modem> {
    let close = Box::pin(future::ready(Ok(())));
    Box::new(Running { modem, close })
}

/// Start the modem at the other end of `connection`, which is a radio of
/// Kenwood.
pub(crate) async fn start<C: Transport + 'static>(
    connection: C,
    callsign: StationCallsign,
    echo: bool,
) -> Result<Box<dyn Modem>, StationError> {
    let config = config(callsign, echo);
    // The task of the modem drops what it has when that fails, and a connection
    // that is only dropped can stay open for a while.
    let (connection, loan) = lend(connection);
    let close: Close = Box::pin(close(loan));
    let mut modem = AsyncModem::spawn(StreamAdapter::new(connection));
    let mut failure = StationError::UnknownModem;
    // A modem gets a configuration only when that is for it.
    for configuration in [
        DstarConfiguration::tm_d750_terminal(),
        DstarConfiguration::th_d75_terminal(),
    ] {
        match DstarModem::initialize(modem, config.clone(), configuration).await {
            Ok(modem) => return Ok(Box::new(Running { modem, close })),
            Err((given_back, error)) => {
                modem = given_back;
                if !is_for_another(&error) {
                    failure = error.into();
                    break;
                }
            }
        }
    }
    // The first error is the one to know.
    let _closed = end(modem, close).await;
    Err(failure)
}

/// What the modem's own echo needs.
fn config(callsign: StationCallsign, echo: bool) -> DstarModemConfig {
    let Ok(config) = DstarModemConfig::new(&callsign.to_string()) else {
        unreachable!("1 to 7 letters and digits are fine for a modem");
    };
    if echo { config.with_echo() } else { config }
}

/// Whether a configuration was not sent, because the modem is another one.
const fn is_for_another(error: &DstarError) -> bool {
    matches!(
        error,
        DstarError::Shell(
            ShellError::ConfigurationModemMismatch
                | ShellError::ConfigurationProtocolMismatch { .. }
        )
    )
}

/// End the task of the modem, drop its stream, and then close the connection.
///
/// The task writes each frame to its end, so nothing waits in the stream then.
async fn end<S: mmdvm::Transport + 'static>(
    modem: AsyncModem<S>,
    close: Close,
) -> Result<(), StationError> {
    let ended = modem.shutdown().await.map(drop);
    let closed = close.await;
    // What failed first is the one to know.
    ended.map_err(|error| StationError::Connection(error.into()))?;
    closed
}

/// Take a connection back, and close it.
async fn close<C: Transport>(loan: Loan<C>) -> Result<(), StationError> {
    let close = async { loan.recall().await.close().await };
    let closed = timeout(CLOSE_LIMIT, close).await;
    closed
        .map_err(|_elapsed| "it did not close in five seconds".into())
        .and_then(|closed| closed.map_err(Into::into))
        .map_err(StationError::Connection)
}
