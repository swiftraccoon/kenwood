//! Serial ports, on macOS, Linux and Windows.
//!
//! A port is a path such as `/dev/cu.usbmodem101`, `/dev/ttyACM0` or `COM5`.
//! This module does not list the ports of a computer and does not find out what
//! is connected to one.

use std::num::NonZeroU32;
use std::time::Duration;
use std::{io, thread};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;
use tokio_serial::{DataBits, Parity, SerialPort, SerialPortBuilder, SerialStream, StopBits};

use crate::{Transport, TransportError};

/// How long [`Transport::close`] waits until the device has taken the last
/// bytes.
const CLOSE_LIMIT: Duration = Duration::from_secs(5);

/// How the two sides stop each other while one of them is busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowControl {
    /// Not at all.
    None,
    /// With the lines RTS and CTS.
    Hardware,
    /// With the characters XON and XOFF.
    Software,
}

impl FlowControl {
    const fn native(self) -> tokio_serial::FlowControl {
        match self {
            Self::None => tokio_serial::FlowControl::None,
            Self::Hardware => tokio_serial::FlowControl::Hardware,
            Self::Software => tokio_serial::FlowControl::Software,
        }
    }
}

/// What opening a port does with one of its control lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    /// Leave the line as it is. The operating system can still change it.
    Preserve,
    /// Switch the line on.
    Assert,
    /// Switch the line off.
    Deassert,
}

impl LineState {
    const fn requested(self) -> Option<bool> {
        match self {
            Self::Preserve => None,
            Self::Assert => Some(true),
            Self::Deassert => Some(false),
        }
    }
}

/// The settings of a serial port. There are always 8 data bits, no parity and 1
/// stop bit.
///
/// There is no default, because the right values depend on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialOptions {
    /// Baud rate. [`Transport::set_baud_rate`] changes it later.
    pub baud: NonZeroU32,
    /// Flow control.
    pub flow_control: FlowControl,
    /// The line DTR, set while the port is opened and once more after that.
    pub dtr: LineState,
    /// The line RTS, set after the port was opened.
    pub rts: LineState,
}

impl SerialOptions {
    fn builder(self, path: &str) -> SerialPortBuilder {
        let builder = tokio_serial::new(path, self.baud.get())
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .flow_control(self.flow_control.native());
        let builder = match self.dtr.requested() {
            Some(state) => builder.dtr_on_open(state),
            None => builder.preserve_dtr_on_open(),
        };
        #[cfg(unix)]
        let builder = builder.exclusive(true);
        builder
    }
}

/// An open serial port, which no other program can open meanwhile.
///
/// A write is finished when the operating system has taken all bytes. It sends
/// them on by itself, so a device that takes nothing is noticed only by its
/// missing answer. An empty write does nothing. Reading and writing have no
/// deadline, but a time limit around them ends them.
///
/// [`close`](Transport::close) first waits until the device has taken
/// everything that was written. After 5 seconds it returns
/// [`TransportError::Disconnected`] with
/// [`TimedOut`](std::io::ErrorKind::TimedOut) instead, and the port is closed
/// as soon as the device takes the rest or is unplugged. A dropped `close`
/// closes the port in the same way. Dropping the transport does not wait, so
/// the last bytes can be lost.
///
/// After closing, reading and writing return [`TransportError::Disconnected`],
/// and closing again succeeds. The transport cannot reopen the port: open a new
/// one, and find out again which device answers.
///
/// At the level `trace` of `tracing`, all bytes that pass the port are logged.
///
/// ```no_run
/// use std::num::NonZeroU32;
/// use kenwood_transport::serial::{FlowControl, LineState, SerialOptions};
/// use kenwood_transport::{SerialTransport, Transport};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let mut port = SerialTransport::open("/dev/ttyACM0", SerialOptions {
///     baud: NonZeroU32::new(9_600).ok_or("no baud rate")?,
///     flow_control: FlowControl::Hardware,
///     dtr: LineState::Assert,
///     rts: LineState::Assert,
/// })?;
/// port.write(b"PING\r").await?;
/// port.close().await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct SerialTransport {
    /// `None` as soon as closing has begun.
    port: Option<SerialStream>,
    /// Path of the port, for errors and the log.
    path: String,
    /// The baud rate that the port accepted last.
    baud: NonZeroU32,
}

impl SerialTransport {
    /// Open the port at `path`.
    ///
    /// This blocks the thread until the operating system has opened the port, which
    /// has no deadline. It sends nothing to the device. If a line cannot be set,
    /// the port is closed again.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] when there is no Tokio runtime, when the
    /// port cannot be opened or when a line cannot be set.
    ///
    /// # Panics
    ///
    /// Panics in a Tokio runtime without I/O. Build it with
    /// [`enable_io`](tokio::runtime::Builder::enable_io) or
    /// [`enable_all`](tokio::runtime::Builder::enable_all).
    pub fn open(path: &str, options: SerialOptions) -> Result<Self, TransportError> {
        if tokio::runtime::Handle::try_current().is_err() {
            return Err(open_error(
                path,
                io::Error::other("no tokio runtime is active on this thread"),
            ));
        }
        tracing::info!(path, ?options, "serial open requested");
        let mut port =
            SerialStream::open(&options.builder(path)).map_err(|error| open_error(path, error))?;
        apply_modem_lines(options, |line, state| match line {
            ModemLine::Dtr => port.write_data_terminal_ready(state),
            ModemLine::Rts => port.write_request_to_send(state),
        })
        .map_err(|error| open_error(path, error))?;
        tracing::info!(path, "serial open completed");
        Ok(Self {
            port: Some(port),
            path: path.to_owned(),
            baud: options.baud,
        })
    }

    fn port_mut(&mut self) -> Result<&mut SerialStream, TransportError> {
        self.port.as_mut().ok_or_else(closed_error)
    }
}

impl Transport for SerialTransport {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        tracing::trace!(path = %self.path, raw = ?data, "serial write requested");
        // Never flush here: that blocks the thread until the device has taken
        // everything, and no time limit of the caller could end it.
        self.port_mut()?
            .write_all(data)
            .await
            .map_err(TransportError::Write)?;
        tracing::debug!(path = %self.path, bytes = data.len(), "serial write completed");
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let count = self
            .port_mut()?
            .read(buffer)
            .await
            .map_err(TransportError::Read)?;
        tracing::debug!(path = %self.path, bytes = count, "serial read completed");
        if let Some(received) = buffer.get(..count) {
            tracing::trace!(path = %self.path, raw = ?received, "serial bytes received");
        }
        Ok(count)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        tracing::info!(path = %self.path, "serial close requested");
        close_port(&mut self.port, CLOSE_LIMIT).await?;
        tracing::info!(path = %self.path, "serial close completed");
        Ok(())
    }

    /// Change the baud rate.
    ///
    /// This blocks the thread.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the port refuses the rate, and
    /// [`TransportError::Disconnected`] if it is closed.
    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        let path = self.path.clone();
        let previous_baud = self.baud;
        let port = self.port_mut()?;
        tracing::debug!(path, %previous_baud, %baud, "serial baud change requested");
        port.set_baud_rate(baud.get())
            .map_err(|error| open_error(&path, error))?;
        self.baud = baud;
        tracing::debug!(path, %baud, "serial baud change completed");
        Ok(())
    }
}

/// The lines that are set after opening, DTR first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModemLine {
    Dtr,
    Rts,
}

fn apply_modem_lines<E>(
    options: SerialOptions,
    mut apply: impl FnMut(ModemLine, bool) -> Result<(), E>,
) -> Result<(), E> {
    for (line, state) in [(ModemLine::Dtr, options.dtr), (ModemLine::Rts, options.rts)] {
        if let Some(requested) = state.requested() {
            apply(line, requested)?;
        }
    }
    Ok(())
}

/// Flush the port and close it.
///
/// Without the flush, macOS throws away what the device has not taken yet. The
/// flush blocks its thread until the device has taken everything, so it gets
/// one of its own, which also closes the port.
async fn close_port<P: io::Write + Send + 'static>(
    slot: &mut Option<P>,
    limit: Duration,
) -> Result<(), TransportError> {
    let Some(mut port) = slot.take() else {
        return Ok(());
    };
    let (sender, receiver) = oneshot::channel();
    let _thread = thread::Builder::new()
        .name("serial-close".to_owned())
        .spawn(move || {
            let flushed = port.flush();
            drop(port);
            // After the limit nobody waits for it.
            drop(sender.send(flushed));
        })
        .map_err(TransportError::Disconnected)?;
    let flushed = match tokio::time::timeout(limit, receiver).await {
        Ok(Ok(flushed)) => flushed,
        Ok(Err(_panicked)) => Err(io::Error::other("the port could not be flushed")),
        Err(_elapsed) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the device does not take the last bytes",
        )),
    };
    flushed.map_err(TransportError::Disconnected)
}

fn closed_error() -> TransportError {
    TransportError::Disconnected(io::Error::new(
        io::ErrorKind::NotConnected,
        "serial endpoint is closed",
    ))
}

fn open_error(path: &str, source: impl Into<io::Error>) -> TransportError {
    TransportError::Open {
        path: path.to_owned(),
        source: source.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::task::Poll;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const TEST_BAUD: NonZeroU32 = NonZeroU32::new(19_200).unwrap();

    const fn options() -> SerialOptions {
        SerialOptions {
            baud: TEST_BAUD,
            flow_control: FlowControl::None,
            dtr: LineState::Preserve,
            rts: LineState::Preserve,
        }
    }

    /// A transport over one end of a pseudo-terminal.
    #[cfg(unix)]
    fn over(port: SerialStream) -> SerialTransport {
        SerialTransport {
            port: Some(port),
            path: "owned-test-pty".to_owned(),
            baud: TEST_BAUD,
        }
    }

    #[test]
    fn builders_pin_exclusive_8n1_and_explicit_flow_and_dtr() {
        for flow_control in [
            FlowControl::None,
            FlowControl::Hardware,
            FlowControl::Software,
        ] {
            for dtr in [LineState::Preserve, LineState::Assert, LineState::Deassert] {
                let options = SerialOptions {
                    flow_control,
                    dtr,
                    ..options()
                };
                let expected_flow = match flow_control {
                    FlowControl::None => tokio_serial::FlowControl::None,
                    FlowControl::Hardware => tokio_serial::FlowControl::Hardware,
                    FlowControl::Software => tokio_serial::FlowControl::Software,
                };
                let expected = tokio_serial::new("synthetic-endpoint", TEST_BAUD.get())
                    .data_bits(DataBits::Eight)
                    .parity(Parity::None)
                    .stop_bits(StopBits::One)
                    .flow_control(expected_flow);
                let expected = match dtr {
                    LineState::Preserve => expected.preserve_dtr_on_open(),
                    LineState::Assert => expected.dtr_on_open(true),
                    LineState::Deassert => expected.dtr_on_open(false),
                };
                #[cfg(unix)]
                let expected = expected.exclusive(true);
                assert_eq!(options.builder("synthetic-endpoint"), expected);
            }
        }
    }

    #[test]
    fn modem_line_policy_preserves_omitted_lines_and_orders_explicit_requests() -> TestResult {
        for dtr in [LineState::Preserve, LineState::Assert, LineState::Deassert] {
            for rts in [LineState::Preserve, LineState::Assert, LineState::Deassert] {
                let options = SerialOptions {
                    dtr,
                    rts,
                    ..options()
                };
                let mut actual = Vec::new();
                apply_modem_lines(options, |line, state| {
                    actual.push((line, state));
                    Ok::<(), io::Error>(())
                })?;
                let mut expected = Vec::new();
                for (line, state) in [(ModemLine::Dtr, dtr), (ModemLine::Rts, rts)] {
                    match state {
                        LineState::Preserve => {}
                        LineState::Assert => expected.push((line, true)),
                        LineState::Deassert => expected.push((line, false)),
                    }
                }
                assert_eq!(actual, expected);
            }
        }
        Ok(())
    }

    #[test]
    fn modem_line_failure_stops_configuration_immediately() {
        let options = SerialOptions {
            dtr: LineState::Assert,
            rts: LineState::Assert,
            ..options()
        };
        let mut calls = Vec::new();
        let result = apply_modem_lines(options, |line, state| {
            calls.push((line, state));
            Err(io::ErrorKind::PermissionDenied)
        });
        assert_eq!(result, Err(io::ErrorKind::PermissionDenied));
        assert_eq!(calls, [(ModemLine::Dtr, true)]);
    }

    #[test]
    fn serial_errors_preserve_kind_path_and_description() -> TestResult {
        for (serial_kind, expected_kind) in [
            (tokio_serial::ErrorKind::NoDevice, io::ErrorKind::NotFound),
            (
                tokio_serial::ErrorKind::Io(io::ErrorKind::PermissionDenied),
                io::ErrorKind::PermissionDenied,
            ),
            (
                tokio_serial::ErrorKind::InvalidInput,
                io::ErrorKind::InvalidInput,
            ),
        ] {
            let error = open_error(
                "synthetic-endpoint",
                tokio_serial::Error::new(serial_kind, "source description"),
            );
            let TransportError::Open { path, source } = error else {
                return Err(format!("expected an open error, got {error:?}").into());
            };
            assert_eq!(path, "synthetic-endpoint");
            assert_eq!(source.kind(), expected_kind);
            assert_eq!(source.to_string(), "source description");
        }
        Ok(())
    }

    #[test]
    fn missing_runtime_fails_before_endpoint_open() -> TestResult {
        let result = SerialTransport::open("synthetic-endpoint", options());
        let Err(TransportError::Open { path, source }) = result else {
            return Err(format!("expected an open error, got {result:?}").into());
        };
        assert_eq!(path, "synthetic-endpoint");
        assert!(source.to_string().contains("tokio runtime"));
        Ok(())
    }

    /// What a [`Port`] tells the test.
    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Flushed,
        Closed,
    }

    enum Flush {
        Works,
        Fails,
        /// Until the test drops the other end.
        Blocks(Receiver<()>),
    }

    struct Port {
        events: Sender<Event>,
        flush: Flush,
    }

    impl Port {
        fn new(flush: Flush) -> (Self, Receiver<Event>) {
            let (events, received) = channel();
            (Self { events, flush }, received)
        }
    }

    impl io::Write for Port {
        fn write(&mut self, _data: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Unsupported.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            drop(self.events.send(Event::Flushed));
            match &self.flush {
                Flush::Works => Ok(()),
                Flush::Fails => Err(io::ErrorKind::BrokenPipe.into()),
                Flush::Blocks(end) => {
                    let _ended = end.recv();
                    Ok(())
                }
            }
        }
    }

    impl Drop for Port {
        fn drop(&mut self) {
            drop(self.events.send(Event::Closed));
        }
    }

    #[tokio::test]
    async fn closing_flushes_first_and_closes_once() -> TestResult {
        let (port, events) = Port::new(Flush::Works);
        let mut slot = Some(port);
        close_port(&mut slot, CLOSE_LIMIT).await?;
        assert!(slot.is_none());
        close_port(&mut slot, CLOSE_LIMIT).await?;
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [Event::Flushed, Event::Closed]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_flush_is_an_error_and_the_port_is_closed() {
        let (port, events) = Port::new(Flush::Fails);
        let mut slot = Some(port);
        let result = close_port(&mut slot, CLOSE_LIMIT).await;
        assert!(
            matches!(&result, Err(TransportError::Disconnected(error)) if error.kind() == io::ErrorKind::BrokenPipe),
            "{result:?}"
        );
        assert!(slot.is_none());
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [Event::Flushed, Event::Closed]
        );
    }

    #[tokio::test]
    async fn closing_does_not_wait_for_ever_for_a_device_that_takes_nothing() -> TestResult {
        let (device, end) = channel();
        let (port, events) = Port::new(Flush::Blocks(end));
        let mut slot = Some(port);
        let result = close_port(&mut slot, Duration::from_millis(10)).await;
        assert!(
            matches!(&result, Err(TransportError::Disconnected(error)) if error.kind() == io::ErrorKind::TimedOut),
            "{result:?}"
        );
        assert!(slot.is_none());
        // Now the device takes the bytes.
        drop(device);
        for expected in [Event::Flushed, Event::Closed] {
            assert_eq!(events.recv_timeout(CLOSE_LIMIT)?, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_dropped_close_still_closes_the_port() -> TestResult {
        let (device, end) = channel();
        let (port, events) = Port::new(Flush::Blocks(end));
        let mut slot = Some(port);
        let mut closing = Box::pin(close_port(&mut slot, CLOSE_LIMIT));
        std::future::poll_fn(|cx| {
            assert!(closing.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(closing);
        assert!(slot.is_none());
        drop(device);
        for expected in [Event::Flushed, Event::Closed] {
            assert_eq!(events.recv_timeout(CLOSE_LIMIT)?, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn closed_endpoints_fail_consistently_without_reopen() -> TestResult {
        let mut transport = SerialTransport {
            port: None,
            path: "synthetic-endpoint".to_owned(),
            baud: TEST_BAUD,
        };
        let mut buffer = [0; 8];
        for result in [
            transport.write(b"abc").await,
            transport.read(&mut buffer).await.map(|_| ()),
            transport.set_baud_rate(TEST_BAUD),
        ] {
            assert!(
                matches!(result, Err(TransportError::Disconnected(error)) if error.kind() == io::ErrorKind::NotConnected)
            );
        }
        transport.close().await?;
        assert!(matches!(
            transport.reopen().await,
            Err(TransportError::ReopenUnsupported)
        ));
        assert!(transport.port.is_none());
        Ok(())
    }

    /// Nobody reads the other side of the terminal, as if the device had stopped.
    /// The thread of the test must not wait for the port, because that could take
    /// for ever.
    #[cfg(unix)]
    #[test]
    fn a_device_that_takes_nothing_does_not_block_the_program() -> TestResult {
        async fn ask_without_an_answer() -> Result<(), String> {
            let (_device, port) = SerialStream::pair().map_err(|error| error.to_string())?;
            let mut transport = over(port);
            let mut answer = [0; 8];
            let exchange = async {
                transport.write(b"ID\r").await?;
                transport.read(&mut answer).await
            };
            let limit = Duration::from_millis(20);
            match tokio::time::timeout(limit, exchange).await {
                Err(_elapsed) => Ok(()),
                Ok(answered) => Err(format!("nobody answers: {answered:?}")),
            }
        }

        let (sender, ended) = channel();
        let _thread = thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
                .and_then(|runtime| runtime.block_on(ask_without_an_answer()));
            drop(sender.send(result));
        });
        ended
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_blocked| "the port blocks the thread")??;
        Ok(())
    }

    /// Without a flush, macOS throws away what the other side has not read yet. So
    /// that side reads only when the port would have been closed long ago. It has a
    /// thread of its own, in case the port blocks this one.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn closing_loses_none_of_the_last_bytes() -> TestResult {
        let (mut device, port) = SerialStream::pair()?;
        let mut transport = over(port);
        let late = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut taken = [0; 1];
            device.read_exact(&mut taken).await.map(|_count| taken)
        });
        transport.write(b"E").await?;
        transport.close().await?;
        assert_eq!(late.await??, *b"E");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pseudo_terminal_exchanges_bytes_after_read_cancellation() -> TestResult {
        let (port, mut peer) = SerialStream::pair()?;
        let mut transport = over(port);
        tokio::time::timeout(Duration::from_secs(2), async {
            transport.write(b"abc").await?;
            let mut received = [0; 3];
            let received_count = peer.read_exact(&mut received).await?;
            assert_eq!(received_count, received.len());
            assert_eq!(received, *b"abc");
            assert!(
                tokio::time::timeout(Duration::from_millis(1), transport.read(&mut received),)
                    .await
                    .is_err(),
                "PTY read completed without a peer reply"
            );
            peer.write_all(b"xyz").await?;
            let mut total = 0;
            while total < received.len() {
                let buffer = received.get_mut(total..).ok_or("invalid receive range")?;
                let count = transport.read(buffer).await?;
                assert_ne!(count, 0, "PTY closed before reply completed");
                total += count;
            }
            assert_eq!(received, *b"xyz");
            assert_eq!(transport.baud, TEST_BAUD);
            transport.close().await?;
            assert!(transport.port.is_none());
            Ok::<(), Box<dyn std::error::Error>>(())
        })
        .await??;
        Ok(())
    }
}
