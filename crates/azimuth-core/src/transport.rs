//! The connection to the radio that the app provides.

use std::collections::VecDeque;
use std::io::Read as _;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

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
/// - Keep received bytes that no `read` has taken yet. A `read` whose task is
///   cancelled takes none; the next one returns them.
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
    ///
    /// A `read` can wait for a long time, and a `write` can come meanwhile. The
    /// core makes no second `read` while it still waits for one.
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

/// A `read` of the app that has not ended yet.
type UnfinishedRead = Pin<Box<dyn Future<Output = Result<Vec<u8>, TransportError>> + Send>>;

/// The connection of the app as the radio library uses it.
///
/// The library stops waiting for a read when a time limit has passed. The app
/// can have taken bytes for it by then. Its `read` therefore goes on, and the
/// next read of the library gets the result.
pub(crate) struct SwiftByteTransport {
    inner: Arc<dyn ByteTransport>,
    /// The lock only makes the type [`Sync`]. Nothing waits for it.
    unfinished_read: Mutex<Option<UnfinishedRead>>,
    /// Bytes that did not fit into the buffer of the library.
    rest: VecDeque<u8>,
}

impl SwiftByteTransport {
    pub(crate) const fn new(inner: Arc<dyn ByteTransport>) -> Self {
        Self {
            inner,
            unfinished_read: Mutex::new(None),
            rest: VecDeque::new(),
        }
    }

    /// Forget what belongs to the connection that ends.
    fn forget_reads(&mut self) {
        *self.unfinished_read() = None;
        self.rest.clear();
    }

    fn unfinished_read(&mut self) -> &mut Option<UnfinishedRead> {
        self.unfinished_read
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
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

/// Let the app read once, and check the length of the result.
async fn read_of_app(
    app: Arc<dyn ByteTransport>,
    maximum: usize,
) -> Result<Vec<u8>, TransportError> {
    let bytes = app
        .read(u32::try_from(maximum).unwrap_or(u32::MAX))
        .await
        .map_err(SwiftByteTransport::read_error)?;
    if bytes.len() > maximum {
        return Err(TransportError::Read(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "the app returned {} bytes, at most {maximum} were asked for",
                bytes.len()
            ),
        )));
    }
    Ok(bytes)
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
        if self.rest.is_empty() {
            let app = Arc::clone(&self.inner);
            let unfinished_read = self.unfinished_read();
            let read =
                unfinished_read.get_or_insert_with(|| Box::pin(read_of_app(app, buffer.len())));
            let result = read.await;
            *unfinished_read = None;
            self.rest = result?.into();
        }
        self.rest.read(buffer).map_err(TransportError::Read)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.forget_reads();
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
        self.forget_reads();
        self.inner.reopen().await.map_err(Self::connection_error)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::{sleep, timeout};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[derive(Debug)]
    struct TestTransport {
        kind: RadioConnection,
        reads: Mutex<VecDeque<Vec<u8>>>,
        /// Time that a `read` needs after it has taken its bytes.
        read_time: Duration,
        writes: Mutex<Vec<Vec<u8>>>,
    }

    impl TestTransport {
        fn new(reads: Vec<Vec<u8>>) -> Self {
            Self {
                kind: RadioConnection::Unknown,
                reads: Mutex::new(reads.into()),
                read_time: Duration::ZERO,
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
            let bytes = self
                .reads
                .lock()
                .map_err(|error| ByteTransportError::Platform {
                    message: error.to_string(),
                })?
                .pop_front()
                .unwrap_or_default();
            sleep(self.read_time).await;
            Ok(bytes)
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
    async fn a_read_that_returns_too_many_bytes_fails() -> TestResult {
        let foreign = Arc::new(TestTransport::new(vec![vec![0_u8; 5], b"ID".to_vec()]));
        let mut adapter = SwiftByteTransport::new(foreign);
        let mut buffer = [0_u8; 4];
        let result = adapter.read(&mut buffer).await;

        assert!(
            matches!(result, Err(TransportError::Read(_))),
            "oversized foreign reads must fail: {result:?}"
        );
        let count = adapter.read(&mut buffer).await?;
        assert_eq!(
            buffer.get(..count),
            Some(b"ID".as_slice()),
            "the next read asks the app again"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_read_loses_no_byte() -> TestResult {
        let app = Arc::new(TestTransport {
            read_time: Duration::from_secs(1),
            ..TestTransport::new(vec![b"ID TH-D75\r".to_vec(), b"TN 0,1\r".to_vec()])
        });
        let mut adapter = SwiftByteTransport::new(app);
        let mut buffer = [0; 32];
        let late = timeout(Duration::from_millis(500), adapter.read(&mut buffer)).await;
        assert!(late.is_err(), "the app is not ready yet: {late:?}");

        let mut small = [0; 3];
        let count = adapter.read(&mut small).await?;
        assert_eq!(
            small.get(..count),
            Some(b"ID ".as_slice()),
            "the start of the answer that the app had taken"
        );
        let count = adapter.read(&mut buffer).await?;
        assert_eq!(
            buffer.get(..count),
            Some(b"TH-D75\r".as_slice()),
            "the rest that did not fit"
        );
        let count = adapter.read(&mut buffer).await?;
        assert_eq!(
            buffer.get(..count),
            Some(b"TN 0,1\r".as_slice()),
            "the next answer"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn bytes_of_an_ended_connection_do_not_reach_the_next_one() -> TestResult {
        for reads_a_part in [false, true] {
            for reopens in [false, true] {
                let app = Arc::new(TestTransport {
                    read_time: Duration::from_secs(1),
                    ..TestTransport::new(vec![b"old".to_vec(), b"new".to_vec()])
                });
                let mut adapter = SwiftByteTransport::new(app);
                let mut buffer = [0; 32];
                let late = timeout(Duration::from_millis(500), adapter.read(&mut buffer)).await;
                assert!(late.is_err(), "the app is not ready yet: {late:?}");
                if reads_a_part {
                    let count = adapter.read(&mut [0]).await?;
                    assert_eq!(count, 1, "two of the three bytes are left");
                }
                if reopens {
                    adapter.reopen().await?;
                } else {
                    adapter.close().await?;
                }

                let count = adapter.read(&mut buffer).await?;
                assert_eq!(
                    buffer.get(..count),
                    Some(b"new".as_slice()),
                    "a part was read: {reads_a_part}, reopened: {reopens}"
                );
            }
        }
        Ok(())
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
