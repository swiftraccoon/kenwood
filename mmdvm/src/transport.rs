//! The stream over which a modem is reached.

use tokio::io::{AsyncRead, AsyncWrite};

/// An open stream to a modem, in both directions.
///
/// Every type that is [`AsyncRead`], [`AsyncWrite`], [`Send`] and [`Unpin`] has
/// this trait, for example a serial port of `tokio-serial`, a TCP connection or
/// [`tokio::io::DuplexStream`]. `kenwood_transport::StreamAdapter` makes such a
/// stream of a connection of that crate.
///
/// The modem must already speak the MMDVM protocol on the stream.
pub trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}
