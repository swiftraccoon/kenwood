//! The connection to the radio that the app provides.

use std::num::NonZeroU32;
use std::sync::Arc;

use async_trait::async_trait;
use kenwood_transport::{Transport, TransportError};

/// Which interface of the radio a connection uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RadioConnection {
    /// Not known, or no connection is open.
    Unknown,
    /// The USB serial interface.
    Usb,
    /// The Bluetooth serial service.
    Bluetooth,
}

/// Why the app could not send or receive.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ByteTransportError {
    /// The operating system or the connection reports an error.
    #[error("{message}")]
    Platform {
        /// The report, as it goes into a log.
        message: String,
    },
}

/// A connection to the radio, which the app provides.
///
/// The core calls it from a background thread. An implementation has to follow
/// these rules:
///
/// - The core can stop waiting for a call at any time and make the next one;
///   the Swift task of the abandoned call is cancelled. Keep what a call uses
///   until it has ended.
/// - Keep received bytes that no `read` has taken yet.
/// - Never send bytes again after a failed or abandoned `write`: a part of them
///   can have reached the radio.
/// - An empty `bytes` or a `max_length` of 0 does nothing.
/// - `connection` and `set_baud_rate` hold up the core while they run. Return
///   at once.
///
/// On a Mac [`BluetoothByteTransport`](crate::BluetoothByteTransport) does the
/// work behind such an implementation for Bluetooth.
#[uniffi::export(rust, foreign)]
#[async_trait]
pub trait ByteTransport: Send + Sync + std::fmt::Debug {
    /// Return the interface of the radio. Direct tuning needs one that is known.
    fn connection(&self) -> RadioConnection;

    /// Send all bytes in their order. Return when all are accepted, or fail.
    async fn write(&self, bytes: Vec<u8>) -> Result<(), ByteTransportError>;

    /// Wait for bytes and return at most `max_length` of them. An empty result
    /// means that the connection has ended, never that nothing has come yet.
    async fn read(&self, max_length: u32) -> Result<Vec<u8>, ByteTransportError>;

    /// Close the connection and end a waiting `read`. A second call does nothing.
    async fn close(&self) -> Result<(), ByteTransportError>;

    /// Close the connection and open the same device again, as after a restart of
    /// the radio. Fail rather than open another device.
    async fn reopen(&self) -> Result<(), ByteTransportError>;

    /// Set the speed of the USB serial interface in bit/s.
    ///
    /// # Errors
    ///
    /// Returns a [`ByteTransportError`] if the interface does not take the speed.
    fn set_baud_rate(&self, baud: u32) -> Result<(), ByteTransportError>;
}

/// The connection of the app as the radio library uses it.
pub(crate) struct SwiftByteTransport {
    inner: Arc<dyn ByteTransport>,
}

impl SwiftByteTransport {
    pub(crate) const fn new(inner: Arc<dyn ByteTransport>) -> Self {
        Self { inner }
    }

    fn read_error(error: ByteTransportError) -> TransportError {
        TransportError::Read(std::io::Error::other(error))
    }

    fn write_error(error: ByteTransportError) -> TransportError {
        TransportError::Write(std::io::Error::other(error))
    }

    fn connection_error(error: ByteTransportError) -> TransportError {
        TransportError::Disconnected(std::io::Error::other(error))
    }
}

impl std::fmt::Debug for SwiftByteTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SwiftByteTransport")
            .finish_non_exhaustive()
    }
}

impl Transport for SwiftByteTransport {
    fn uses_usb_serial(&self) -> bool {
        self.inner.connection() == RadioConnection::Usb
    }

    fn uses_bluetooth(&self) -> bool {
        self.inner.connection() == RadioConnection::Bluetooth
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data.is_empty() {
            return Ok(());
        }
        self.inner
            .write(data.to_vec())
            .await
            .map_err(Self::write_error)
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let maximum = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let bytes = self.inner.read(maximum).await.map_err(Self::read_error)?;
        if bytes.len() > buffer.len() {
            return Err(TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "the app returned {} bytes, at most {} were asked for",
                    bytes.len(),
                    buffer.len()
                ),
            )));
        }
        let destination = buffer.get_mut(..bytes.len()).ok_or_else(|| {
            TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the bytes that the app returned do not fit the buffer",
            ))
        })?;
        destination.copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close().await.map_err(Self::connection_error)
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.inner
            .set_baud_rate(baud.get())
            .map_err(|error| TransportError::Open {
                path: "connection of the app".to_owned(),
                source: std::io::Error::other(error),
            })
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.inner.reopen().await.map_err(Self::connection_error)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[derive(Debug)]
    struct TestTransport {
        kind: RadioConnection,
        reads: Mutex<VecDeque<Vec<u8>>>,
        writes: Mutex<Vec<Vec<u8>>>,
    }

    impl TestTransport {
        fn new(reads: Vec<Vec<u8>>) -> Self {
            Self {
                kind: RadioConnection::Unknown,
                reads: Mutex::new(reads.into()),
                writes: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ByteTransport for TestTransport {
        fn connection(&self) -> RadioConnection {
            self.kind
        }

        async fn write(&self, bytes: Vec<u8>) -> Result<(), ByteTransportError> {
            self.writes
                .lock()
                .map_err(|error| ByteTransportError::Platform {
                    message: error.to_string(),
                })?
                .push(bytes);
            Ok(())
        }

        async fn read(&self, _max_length: u32) -> Result<Vec<u8>, ByteTransportError> {
            Ok(self
                .reads
                .lock()
                .map_err(|error| ByteTransportError::Platform {
                    message: error.to_string(),
                })?
                .pop_front()
                .unwrap_or_default())
        }

        async fn close(&self) -> Result<(), ByteTransportError> {
            Ok(())
        }

        async fn reopen(&self) -> Result<(), ByteTransportError> {
            Ok(())
        }

        fn set_baud_rate(&self, _baud: u32) -> Result<(), ByteTransportError> {
            Ok(())
        }
    }

    #[test]
    fn the_connection_tells_which_interface_it_is() {
        for (kind, usb, bluetooth) in [
            (RadioConnection::Unknown, false, false),
            (RadioConnection::Usb, true, false),
            (RadioConnection::Bluetooth, false, true),
        ] {
            let transport = TestTransport {
                kind,
                ..TestTransport::new(Vec::new())
            };
            let adapter = SwiftByteTransport::new(Arc::new(transport));
            assert_eq!(adapter.uses_usb_serial(), usb);
            assert_eq!(adapter.uses_bluetooth(), bluetooth);
        }
    }

    #[tokio::test]
    async fn bytes_pass_unchanged_in_both_directions() -> TestResult {
        let foreign = Arc::new(TestTransport::new(vec![b"ID TH-D75\r".to_vec()]));
        let mut adapter = SwiftByteTransport::new(foreign.clone());
        adapter.write(b"ID\r").await?;
        let mut buffer = [0_u8; 32];
        let count = adapter.read(&mut buffer).await?;

        assert_eq!(buffer.get(..count), Some(b"ID TH-D75\r".as_slice()));
        let writes = foreign
            .writes
            .lock()
            .map_err(|error| error.to_string())?
            .clone();
        assert_eq!(writes.as_slice(), &[b"ID\r".to_vec()]);
        Ok(())
    }

    #[tokio::test]
    async fn a_read_that_returns_too_many_bytes_fails() {
        let foreign = Arc::new(TestTransport::new(vec![vec![0_u8; 5]]));
        let mut adapter = SwiftByteTransport::new(foreign);
        let mut buffer = [0_u8; 4];
        let result = adapter.read(&mut buffer).await;

        assert!(
            matches!(result, Err(TransportError::Read(_))),
            "oversized foreign reads must fail: {result:?}"
        );
    }

    #[tokio::test]
    async fn empty_reads_and_writes_do_not_reach_swift() -> TestResult {
        let foreign = Arc::new(TestTransport::new(vec![b"ID TH-D75\r".to_vec()]));
        let mut adapter = SwiftByteTransport::new(foreign.clone());
        adapter.write(&[]).await?;
        assert_eq!(adapter.read(&mut []).await?, 0);
        assert!(
            foreign
                .writes
                .lock()
                .map_err(|error| error.to_string())?
                .is_empty(),
            "empty write invoked the foreign callback"
        );
        let mut buffer = [0; 32];
        let count = adapter.read(&mut buffer).await?;
        assert_eq!(
            buffer.get(..count),
            Some(b"ID TH-D75\r".as_slice()),
            "empty read consumed pending bytes"
        );
        Ok(())
    }

    #[test]
    fn an_error_of_swift_stays_the_cause() -> TestResult {
        let original = ByteTransportError::Platform {
            message: "injected USB failure".to_owned(),
        };
        let failure = SwiftByteTransport::write_error(original.clone());
        let TransportError::Write(error) = failure else {
            return Err("expected write failure".into());
        };
        assert_eq!(
            error
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<ByteTransportError>()),
            Some(&original)
        );
        Ok(())
    }
}
