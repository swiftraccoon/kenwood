//! Connections for tests to a radio that follows a script.

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use async_trait::async_trait;
use kenwood_thd75::Radio;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_transport::{MockTransport, Transport, TransportError};
use tokio::sync::Mutex;
use tokio::time::sleep;

use crate::terminal_mode::transport_error_detail;
use crate::transport::{ByteTransport, ByteTransportError, RadioConnection};

/// A borrowed [`MockTransport`] as a USB connection, so that a test can look at
/// it afterwards.
pub(crate) struct Script<'a>(pub(crate) &'a mut MockTransport);

impl Transport for Script<'_> {
    fn uses_usb_serial(&self) -> bool {
        true
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(data).await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.reopen().await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }
}

/// A connection of an app that has no more time when the radio gets a certain
/// command.
pub(crate) struct EndsAt<T> {
    radio: T,
    stop: McpStop,
    command: Vec<u8>,
}

impl<T: Transport> EndsAt<T> {
    /// Return a radio whose transfers end early after `command`.
    pub(crate) fn radio(radio: T, command: &[u8]) -> Radio<Self> {
        let stop = McpStop::default();
        let mut ending = Radio::new(Self {
            radio,
            stop: stop.clone(),
            command: command.to_vec(),
        });
        ending.set_mcp_stop(stop);
        ending
    }
}

impl<T: Transport> Transport for EndsAt<T> {
    fn uses_bluetooth(&self) -> bool {
        self.radio.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.radio.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data == self.command {
            self.stop.request();
        }
        self.radio.write(data).await
    }

    async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
        self.radio.read(data).await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.radio.reopen().await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.radio.close().await
    }
}

/// A [`MockTransport`] for code that takes the connection and closes it. A
/// clone lets the test look at it afterwards.
#[derive(Debug, Clone)]
pub(crate) struct SharedScript {
    radio: Arc<Mutex<MockTransport>>,
    closes: Arc<AtomicUsize>,
    /// Whether closing fails.
    stuck: bool,
}

impl SharedScript {
    /// Connect to a radio that is silent after the end of `script`.
    pub(crate) fn new(mut script: MockTransport) -> Self {
        script.pend_when_empty();
        Self {
            radio: Arc::new(Mutex::new(script)),
            closes: Arc::default(),
            stuck: false,
        }
    }

    /// Let every call of `close` fail.
    pub(crate) fn stuck(self) -> Self {
        Self {
            stuck: true,
            ..self
        }
    }

    /// Check that the radio got the whole script, and return how often the
    /// connection was closed.
    pub(crate) async fn finish(&self) -> usize {
        let radio = self.radio.lock().await;
        radio.assert_complete();
        radio.assert_reopen_script_complete();
        drop(radio);
        self.closes.load(Ordering::Acquire)
    }
}

impl Transport for SharedScript {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.radio.lock().await.write(data).await
    }

    async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
        self.radio.lock().await.read(data).await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.radio.lock().await.reopen().await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        let _before = self.closes.fetch_add(1, Ordering::AcqRel);
        self.radio.lock().await.close().await?;
        if self.stuck {
            return Err(TransportError::Disconnected(std::io::Error::other("stuck")));
        }
        Ok(())
    }
}

/// A connection of the app, as the core gets it from Swift.
#[derive(Debug)]
pub(crate) struct ScriptedConnection {
    radio: Mutex<MockTransport>,
    /// Whether the core did more than reading and writing.
    touched: AtomicBool,
}

impl ScriptedConnection {
    /// Connect to a radio that is silent after the end of `script`.
    pub(crate) fn new(mut script: MockTransport) -> Arc<Self> {
        script.pend_when_empty();
        Arc::new(Self {
            radio: Mutex::new(script),
            touched: AtomicBool::new(false),
        })
    }

    /// Return whether the core closed or changed the connection.
    pub(crate) fn touched(&self) -> bool {
        self.touched.load(Ordering::Acquire)
    }

    /// Return what the core sent.
    pub(crate) async fn sent(&self) -> Vec<Vec<u8>> {
        self.radio.lock().await.writes().to_vec()
    }

    fn touch(&self) {
        self.touched.store(true, Ordering::Release);
    }
}

fn app_error(error: &TransportError) -> ByteTransportError {
    ByteTransportError::Platform {
        message: transport_error_detail(error),
    }
}

#[async_trait]
impl ByteTransport for ScriptedConnection {
    fn connection(&self) -> RadioConnection {
        RadioConnection::Usb
    }

    async fn write(&self, bytes: Vec<u8>) -> Result<(), ByteTransportError> {
        let result = self.radio.lock().await.write(&bytes).await;
        result.map_err(|error| app_error(&error))
    }

    async fn read(&self, max_length: u32) -> Result<Vec<u8>, ByteTransportError> {
        let mut buffer = vec![0; usize::try_from(max_length).unwrap_or(usize::MAX)];
        loop {
            // Look, and let go of the radio: a write can come during a read.
            let mut radio = self.radio.lock().await;
            let read = pin!(radio.read(&mut buffer)).poll(&mut Context::from_waker(Waker::noop()));
            drop(radio);
            if let Poll::Ready(result) = read {
                buffer.truncate(result.map_err(|error| app_error(&error))?);
                return Ok(buffer);
            }
            sleep(Duration::from_millis(1)).await;
        }
    }

    async fn close(&self) -> Result<(), ByteTransportError> {
        self.touch();
        Ok(())
    }

    async fn reopen(&self) -> Result<(), ByteTransportError> {
        self.touch();
        Ok(())
    }

    fn set_baud_rate(&self, _baud: u32) -> Result<(), ByteTransportError> {
        self.touch();
        Ok(())
    }
}
