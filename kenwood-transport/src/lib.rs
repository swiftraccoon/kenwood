#![doc = include_str!("../README.md")]

use std::future::Future;
use std::num::NonZeroU32;

pub use error::TransportError;
pub use mock::MockTransport;
#[cfg(feature = "serial")]
pub use serial::SerialTransport;
pub use stream::{StreamAdapter, StreamRecoveryError};

#[cfg(feature = "native-bluetooth")]
pub mod bluetooth;
pub mod error;
pub mod mock;
#[cfg(feature = "serial")]
pub mod serial;
pub mod stream;

/// An asynchronous, exclusively owned byte connection.
///
/// Implementations provide I/O and connection ownership, not protocol framing,
/// device identification, operating-mode transitions or retry policy. A
/// successful operation reaches its backend's documented completion boundary
/// and no further: never peer receipt or command acceptance.
///
/// The trait imposes no common I/O deadline. Callers own protocol deadlines,
/// preserve operation and cleanup errors separately, and consult the concrete
/// backend before canceling an operation or treating a closed connection as
/// fully released.
///
/// Implement this trait for application-specific byte connections. It uses
/// statically dispatched futures, so it is intended for generic bounds rather
/// than trait objects. The [crate examples](crate) show mock exchanges and the
/// Tokio stream adapter.
pub trait Transport: Send + Sync {
    /// Whether this connection is known to depend on Bluetooth.
    ///
    /// Bluetooth backends return `true` so a model driver can refuse to
    /// disable its own control link. Wrappers must forward the underlying
    /// value. The default covers other and unidentified transports, so
    /// `false` alone cannot establish USB connectivity.
    fn uses_bluetooth(&self) -> bool {
        false
    }

    /// Whether the serial endpoint was identified as a USB device.
    ///
    /// Return `true` only for a known USB serial connection. The default
    /// covers other and unidentified endpoints, including opaque serial
    /// paths. Wrappers should forward the underlying value. Callers must
    /// verify the attached device's identity separately after reopening.
    fn uses_usb_serial(&self) -> bool {
        false
    }

    /// Submit all supplied bytes according to the backend's completion contract.
    ///
    /// Linux RFCOMM completes socket submission. Serial completes its write
    /// and the stream flush behind it. macOS native
    /// Bluetooth completes a write to the helper's stdin pipe, not an RFCOMM
    /// write-completion callback. The mock matches one scripted write and
    /// queues its response. [`StreamAdapter`] preserves these boundaries.
    ///
    /// Empty writes are backend-specific: they can flush a serial stream,
    /// consume a mock expectation, or be a native no-op.
    ///
    /// # Cancellation safety
    ///
    /// A dropped future may already have transmitted a prefix, so a resend can
    /// duplicate bytes on the wire. Canceling a pending native Bluetooth write
    /// retires the Linux socket or invalidates the macOS helper.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Write`] for a backend write failure, or an
    /// implementation-specific connection error. An error does not identify
    /// how many bytes, if any, reached the peer.
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send;

    /// Read available bytes into `buf`, returning the initialized byte count.
    ///
    /// A short read is normal and does not delimit a protocol message. For a
    /// nonempty buffer, `Ok(0)` represents EOF; a backend may instead report
    /// EOF as an error. Serial and Linux RFCOMM forward EOF, macOS Bluetooth reports
    /// [`TransportError::Read`] with [`std::io::ErrorKind::UnexpectedEof`],
    /// and the mock returns its explicitly scripted EOF. [`StreamAdapter`]
    /// treats either form as terminal.
    ///
    /// An empty buffer performs no transfer, so it never reports EOF: native
    /// Bluetooth returns zero immediately, serial can still reject a closed
    /// descriptor, and a mock still follows its pending read script. Use a
    /// nonempty buffer for actual I/O. Serial and native reads have no intrinsic
    /// deadline. An empty mock script returns `WouldBlock` unless configured
    /// to remain pending; scripted hangs require a caller-owned timeout.
    ///
    /// # Cancellation safety
    ///
    /// This future must be cancellation-safe: if it is dropped while pending,
    /// the next call must still be able to deliver every byte that was not
    /// returned to the caller. [`StreamAdapter`] deliberately races a pending
    /// read against outbound work so one blocked read cannot prevent a write;
    /// that race cancels and recreates the losing read future.
    ///
    /// Returning a count larger than `buf.len()` violates this trait's
    /// contract. Consumers treat that as terminal transport corruption rather
    /// than indexing beyond the initialized region.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Read`] for a backend read failure, or an
    /// implementation-specific connection error. Previously returned bytes
    /// remain the caller's responsibility after an error.
    /// A mock reports [`std::io::ErrorKind::InvalidInput`] when its scripted
    /// delay exceeds the monotonic clock's representable range.
    fn read(
        &mut self,
        buf: &mut [u8],
    ) -> impl Future<Output = Result<usize, TransportError>> + Send;

    /// Attempt to close the connection and report the backend's cleanup result.
    ///
    /// Closing releases the backend's connection: it flushes no protocol
    /// exchange, restores no device mode, and cancels no native operation the
    /// operating system still owns. Preserve this result independently of any
    /// preceding I/O error.
    ///
    /// # Cancellation and execution
    ///
    /// There is no trait-wide deadline or cancellation guarantee. Serial takes
    /// its descriptor before awaiting shutdown, so cancellation still leaves
    /// it closed. Linux RFCOMM drops the socket. macOS Bluetooth performs bounded synchronous helper cleanup
    /// in one poll; an async timeout cannot preempt that poll. Its Drop path
    /// can block similarly. Mock close only clears pending responses and
    /// retains future scripted exchanges; it models no physical resource.
    ///
    /// Repeated serial/mock and Linux RFCOMM closes succeed. macOS close retains its first
    /// cleanup outcome, including failure, and repeats it on every later call.
    ///
    /// # Errors
    ///
    /// Serial shutdown reports [`TransportError::Disconnected`]; native cleanup
    /// reports [`TransportError::BluetoothClose`]. Other implementations may
    /// provide their own connection errors.
    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send;

    /// Change the transport baud rate.
    ///
    /// The caller supplies the protocol's required rate. Transports without a
    /// configurable baud rate may use this default no-op implementation.
    ///
    /// # Errors
    ///
    /// The serial backend returns [`TransportError::Open`] if the baud rate
    /// cannot be applied, and [`TransportError::Disconnected`] if
    /// its descriptor is closed. The default implementation always succeeds;
    /// other implementations define their own errors.
    ///
    /// # Examples
    ///
    /// Zero cannot cross the transport boundary:
    ///
    /// ```compile_fail
    /// use kenwood_transport::{MockTransport, Transport};
    /// let mut transport = MockTransport::new();
    /// let _result = transport.set_baud_rate(0);
    /// ```
    fn set_baud_rate(&mut self, _baud: NonZeroU32) -> Result<(), TransportError> {
        Ok(())
    }

    /// Re-establish a dropped connection using its original identity.
    ///
    /// Implementations own their platform's full recovery sequence,
    /// including any mandatory release/settle delays. The default declines:
    /// transports that cannot recover their own connection report
    /// [`TransportError::ReopenUnsupported`], and the caller must build a fresh
    /// transport instead. Reopening restores the byte connection only; no
    /// protocol handshake or mode command is sent.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ReopenUnsupported`] if this transport cannot
    /// reopen; implementation-specific errors otherwise.
    fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        async { Err(TransportError::ReopenUnsupported) }
    }
}
