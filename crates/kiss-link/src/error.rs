//! Why a link ends.

use kenwood_transport::TransportError;
use thiserror::Error;

use crate::link::WRITE_TIMEOUT;

/// Why the connection to the modem cannot be used any more.
///
/// The first four end the link: take the transport back with
/// [`KissLink::into_transport`](crate::KissLink::into_transport), and connect
/// again. What the modem sends is never an error, see
/// [`Received`](crate::Received).
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum KissLinkError {
    /// Reading or writing failed.
    #[error("the connection to the modem failed")]
    Transport(#[from] TransportError),
    /// The connection has ended at the other side.
    #[error("the connection to the modem has ended")]
    Closed,
    /// The connection did not take a frame within [`WRITE_TIMEOUT`].
    #[error("the modem did not take a frame within {} seconds", WRITE_TIMEOUT.as_secs())]
    WriteTimeout,
    /// An earlier call has returned one of the errors above. Nothing was sent
    /// or read since.
    #[error("the connection to the modem failed before; connect again")]
    Failed,
    /// KISS mode was ended with [`KissLink::end`](crate::KissLink::end), and
    /// this call wanted to go on with it.
    #[error("KISS mode was ended on this connection")]
    Ended,
}
