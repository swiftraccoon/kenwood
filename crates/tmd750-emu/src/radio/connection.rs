//! An open port of the radio, for everything that talks to a radio.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::io;
use std::task::Poll;
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};

use super::{EmulatedRadio, Port};

/// Time between two looks for bytes from the radio.
const POLL_INTERVAL: Duration = Duration::from_millis(1);

/// An open port of an [`EmulatedRadio`].
///
/// The port is free again when the connection is closed or dropped. When the
/// radio starts again, as it does at the end of a programming session, its
/// ports vanish: reading and writing fail then with
/// [`io::ErrorKind::NotConnected`], and a new connection is needed.
#[derive(Debug)]
pub struct Connection {
    radio: EmulatedRadio,
    port: Port,
    /// The start of the main unit after which the port was opened.
    start: u32,
    /// Bytes from the radio that nobody has read.
    waiting: VecDeque<u8>,
    is_open: bool,
}

impl Connection {
    pub(super) const fn new(radio: EmulatedRadio, port: Port, start: u32) -> Self {
        Self {
            radio,
            port,
            start,
            waiting: VecDeque::new(),
            is_open: true,
        }
    }

    /// The radio at the other end.
    #[must_use]
    pub const fn radio(&self) -> &EmulatedRadio {
        &self.radio
    }

    /// The port.
    #[must_use]
    pub const fn port(&self) -> Port {
        self.port
    }

    /// Let the radio catch up with the clock, or stop where it answers at the
    /// port `until_answer_at`.
    fn follow(&mut self, until_answer_at: Option<Port>) -> io::Result<()> {
        if !self.is_open {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the connection was closed",
            ));
        }
        let (now, port, start) = (self.radio.now(), self.port, self.start);
        let received = self
            .radio
            .with(move |unit| {
                unit.run(now, until_answer_at)?;
                Ok(unit.panel().fetch(port, start))
            })
            .map_err(io::Error::other)?;
        let Some(received) = received else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the radio has started again",
            ));
        };
        self.waiting.extend(received);
        Ok(())
    }

    fn release(&mut self) {
        if std::mem::replace(&mut self.is_open, false) {
            let (port, start) = (self.port, self.start);
            self.radio
                .hand_over(move |unit| unit.panel().close(port, start));
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.release();
    }
}

impl Transport for Connection {
    fn uses_usb_serial(&self) -> bool {
        self.port == Port::PanelUsb
    }

    fn uses_bluetooth(&self) -> bool {
        self.port == Port::Bluetooth
    }

    /// Hand all bytes to the radio at once.
    ///
    /// # Errors
    /// Returns [`TransportError::Write`] when the radio has stopped or started
    /// again, or when the connection was closed.
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        poll_fn(move |_context| {
            // The bytes arrive now, and not when an answer came that nobody has read.
            Poll::Ready(self.follow(None).map_err(TransportError::Write).map(|()| {
                let (port, bytes) = (self.port, data.to_vec());
                self.radio.hand_over(move |unit| unit.send(port, &bytes));
            }))
        })
    }

    /// Wait for bytes from the radio.
    ///
    /// # Errors
    /// Returns [`TransportError::Read`] when the radio has stopped or started
    /// again, or when the connection was closed. Bytes that were sent before
    /// can still be read.
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.waiting.is_empty() {
            self.follow(Some(self.port)).map_err(TransportError::Read)?;
            if self.waiting.is_empty() {
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
        let length = buf.len().min(self.waiting.len());
        for (target, byte) in buf.iter_mut().zip(self.waiting.drain(..length)) {
            *target = byte;
        }
        Ok(length)
    }

    /// Free the port.
    ///
    /// # Errors
    /// Never fails.
    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        poll_fn(move |_context| {
            self.release();
            Poll::Ready(Ok(()))
        })
    }
}
