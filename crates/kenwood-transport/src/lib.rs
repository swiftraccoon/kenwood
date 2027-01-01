#![doc = include_str!("../README.md")]

use std::future::Future;
use std::num::NonZeroU32;

pub use error::TransportError;
pub use loan::{Lent, Loan, lend};
pub use mock::MockTransport;
#[cfg(feature = "serial")]
pub use serial::SerialTransport;
pub use stream::{StreamAdapter, StreamRecoveryError};

pub mod bluetooth;
pub mod error;
pub mod loan;
pub mod mock;
#[cfg(feature = "serial")]
pub mod serial;
pub mod stream;

/// A connection that carries bytes in both directions and has one owner.
///
/// It has no messages: one read can return a part of an answer, or more than
/// one answer. It has no deadlines either: put `tokio::time::timeout` around a
/// call, and look up at the method what a dropped call leaves behind. The
/// documentation of each type says what it adds to this.
///
/// Implement the trait to use a connection of your own with code that takes any
/// transport. Its methods return `impl Future`, so it serves as a bound of
/// generic functions, and there is no `dyn Transport`.
///
/// ```
/// use kenwood_transport::{Transport, TransportError};
/// use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
///
/// /// A Tokio stream, such as a `TcpStream`, as a transport.
/// struct Stream<S>(S);
///
/// impl<S: AsyncRead + AsyncWrite + Unpin + Send + Sync> Transport for Stream<S> {
///     async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
///         self.0.write_all(data).await.map_err(TransportError::Write)?;
///         self.0.flush().await.map_err(TransportError::Write)
///     }
///
///     async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
///         self.0.read(buf).await.map_err(TransportError::Read)
///     }
///
///     async fn close(&mut self) -> Result<(), TransportError> {
///         self.0.shutdown().await.map_err(TransportError::Disconnected)
///     }
/// }
/// ```
pub trait Transport: Send + Sync {
    /// Return whether the connection uses Bluetooth.
    ///
    /// A program needs this before it switches off the Bluetooth of a device, since
    /// it would cut its own connection. `false` can also mean that the type does
    /// not know. A type that wraps another one passes on the answer of that one.
    fn uses_bluetooth(&self) -> bool {
        false
    }

    /// Return whether the connection is a serial port that is known to be a USB
    /// device.
    ///
    /// `false` can also mean that the type does not know: `SerialTransport` opens
    /// any path and returns `false`. A type that wraps another one passes on the
    /// answer of that one.
    fn uses_usb_serial(&self) -> bool {
        false
    }

    /// Write all of `data`.
    ///
    /// `Ok` means that the backend has taken every byte; each type says what that
    /// is. It never means that the device has received them, which only its answer
    /// can tell. What an empty `data` does depends on the type.
    ///
    /// # Cancellation
    ///
    /// After an error, or when the future was dropped, the device can have received
    /// the beginning of `data`. Bring it to a known state before you send the same
    /// bytes again. Both kinds of Bluetooth connection end in this case.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Write`] if writing fails. A closed serial port or
    /// Linux socket returns [`TransportError::Disconnected`].
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send;

    /// Wait for bytes and read them into `buf`.
    ///
    /// Returns how many there are, which says nothing about the length of a
    /// message. With a nonempty `buf`, `Ok(0)` means that the connection has ended;
    /// Bluetooth on macOS reports the end as an error instead. An empty `buf` reads
    /// nothing and does not tell whether the connection has ended.
    ///
    /// An implementation must not return more than `buf.len()`. [`StreamAdapter`]
    /// ends with an error then.
    ///
    /// # Cancellation
    ///
    /// A dropped future loses no byte: the next call returns what the dropped one
    /// would have. Every implementation must keep to this, because
    /// [`StreamAdapter`] drops a waiting read whenever there is something to write.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Read`] if reading fails. A closed serial port or
    /// Linux socket returns [`TransportError::Disconnected`].
    fn read(
        &mut self,
        buf: &mut [u8],
    ) -> impl Future<Output = Result<usize, TransportError>> + Send;

    /// Close the connection and return how that went.
    ///
    /// This sends no command, so the device stays in its mode. Call it after a
    /// failed read or write too, and keep both errors: they tell different things.
    /// Dropping a transport closes the connection as well but reports nothing, and
    /// the bytes that were written last can be lost.
    ///
    /// # Cancellation
    ///
    /// Depends on the type. A serial port is closed even if the future is dropped;
    /// a Linux socket and a mock close at once; macOS closes without yielding, so a
    /// timeout has no effect.
    ///
    /// # Errors
    ///
    /// A serial port returns [`TransportError::Disconnected`] if the device did not
    /// take the last bytes. Bluetooth on macOS returns
    /// [`TransportError::BluetoothClose`] unless the channel is known to be closed.
    /// The transport is unusable after an error too.
    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send;

    /// Change the baud rate.
    ///
    /// A connection without a baud rate does nothing and returns `Ok`.
    ///
    /// # Errors
    ///
    /// A serial port returns [`TransportError::Open`] if it refuses the rate, and
    /// [`TransportError::Disconnected`] if it is closed.
    fn set_baud_rate(&mut self, _baud: NonZeroU32) -> Result<(), TransportError> {
        Ok(())
    }

    /// Connect again to the same device, after the connection was closed or lost.
    ///
    /// This sends no command. What answers can be in another state than before, or
    /// be another device on the same port: find out before you go on. An
    /// implementation also waits as long as its system needs between closing and
    /// opening.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ReopenUnsupported`] if the type cannot do this,
    /// which is the default. Create a new transport then.
    fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        async { Err(TransportError::ReopenUnsupported) }
    }
}
