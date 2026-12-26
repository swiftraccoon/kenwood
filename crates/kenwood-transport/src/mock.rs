//! A connection without a device, for tests.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use crate::error::TransportError;

use super::Transport;

/// What one [`MockTransport::read`] does.
#[derive(Debug, Clone)]
enum MockRead {
    /// Return these bytes.
    Data(Vec<u8>),
    /// Return these bytes after a time.
    Delayed { bytes: Vec<u8>, delay: Duration },
    /// Return `Ok(0)`, the end of the connection.
    Eof,
    /// Wait forever.
    Hang,
}

/// A connection that follows a script, for tests without a device.
///
/// Each step names the bytes of the next write and what the device answers. A
/// write of other bytes returns an error and uses up its step, so check the
/// result of every write. Reads return the answers, in parts if the buffer is
/// small.
///
/// With nothing to read, a read returns [`std::io::ErrorKind::WouldBlock`].
/// After [`pend_when_empty`](Self::pend_when_empty) it waits forever, like a
/// quiet line.
///
/// Closing drops the answers that were not read and keeps the remaining steps,
/// for code that connects again. The mock does not check whether it is open.
///
/// ```
/// use std::time::Duration;
/// use kenwood_transport::{MockTransport, Transport};
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let mut device = MockTransport::new();
///     device.expect_partial_then_hang(b"PING\r", b"PO");
///
///     device.write(b"PING\r").await?;
///     let mut buffer = [0; 64];
///     assert_eq!(device.read(&mut buffer).await?, 2);
///     let rest = device.read(&mut buffer);
///     assert!(tokio::time::timeout(Duration::from_millis(10), rest).await.is_err());
///
///     device.assert_complete();
///     Ok(())
/// }
/// ```
#[derive(Debug)]
pub struct MockTransport {
    exchanges: VecDeque<(Vec<u8>, Vec<MockRead>)>,
    pending: VecDeque<MockRead>,
    writes: Vec<Vec<u8>>,
    accept_any_write: bool,
    pend_when_empty: bool,
    /// When the delay of the first entry began. It outlives a dropped read, so that
    /// the time passes even for a reader that keeps dropping its reads.
    delay_started: Option<tokio::time::Instant>,
    /// Results of the next [`Transport::reopen`] calls. Without one, it succeeds.
    reopen_script: VecDeque<Result<(), TransportError>>,
}

impl MockTransport {
    /// Create a mock without a script.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            exchanges: VecDeque::new(),
            pending: VecDeque::new(),
            writes: Vec::new(),
            accept_any_write: false,
            pend_when_empty: false,
            delay_started: None,
            reopen_script: VecDeque::new(),
        }
    }

    /// Add the result of the next [`Transport::reopen`]. Without one, it succeeds.
    pub fn expect_reopen(&mut self, outcome: Result<(), TransportError>) {
        self.reopen_script.push_back(outcome);
    }

    /// Expect the write of `command` and answer it with `response`.
    ///
    /// An empty `response` is no answer. To end the connection instead, use
    /// [`expect_eof`](Self::expect_eof).
    pub fn expect<'input>(
        &mut self,
        command: impl Into<Cow<'input, [u8]>>,
        response: impl Into<Cow<'input, [u8]>>,
    ) {
        let response = response.into();
        let reads = if response.is_empty() {
            Vec::new()
        } else {
            vec![MockRead::Data(response.into_owned())]
        };
        self.exchanges
            .push_back((command.into().into_owned(), reads));
    }

    /// Expect the write of `command` and answer it in several pieces, at most one
    /// for each read.
    ///
    /// This can be an answer that arrives in parts, or other traffic before it.
    pub fn expect_reads<'input, B: Into<Cow<'input, [u8]>>>(
        &mut self,
        command: B,
        responses: impl IntoIterator<Item = Vec<u8>>,
    ) {
        let reads = responses.into_iter().map(MockRead::Data).collect();
        self.exchanges
            .push_back((command.into().into_owned(), reads));
    }

    /// Expect the write of `command` and end the connection: the next read returns
    /// `Ok(0)`.
    pub fn expect_eof<'input, B: Into<Cow<'input, [u8]>>>(&mut self, command: B) {
        self.exchanges
            .push_back((command.into().into_owned(), vec![MockRead::Eof]));
    }

    /// Expect the write of `command` and never answer. The next read waits forever.
    pub fn expect_hang<'input, B: Into<Cow<'input, [u8]>>>(&mut self, command: B) {
        self.exchanges
            .push_back((command.into().into_owned(), vec![MockRead::Hang]));
    }

    /// Expect the write of `command`, answer with `partial` and then stay silent.
    pub fn expect_partial_then_hang<'input>(
        &mut self,
        command: impl Into<Cow<'input, [u8]>>,
        partial: impl Into<Cow<'input, [u8]>>,
    ) {
        self.exchanges.push_back((
            command.into().into_owned(),
            vec![MockRead::Data(partial.into().into_owned()), MockRead::Hang],
        ));
    }

    /// Expect the write of `command`, answer with `partial` and stay silent until
    /// the waiting read is dropped. The read after that returns `late`.
    ///
    /// This is an answer that arrives after its deadline, where a program can take
    /// the rest for the answer to its next command.
    pub fn expect_partial_then_hang_with_late<'input>(
        &mut self,
        command: impl Into<Cow<'input, [u8]>>,
        partial: impl Into<Cow<'input, [u8]>>,
        late: impl Into<Cow<'input, [u8]>>,
    ) {
        self.exchanges.push_back((
            command.into().into_owned(),
            vec![
                MockRead::Data(partial.into().into_owned()),
                MockRead::Hang,
                MockRead::Data(late.into().into_owned()),
            ],
        ));
    }

    /// Load a script from a text file.
    ///
    /// A line that begins with `> ` is a command, and the next line that begins
    /// with `< ` is its answer. `\r` stands for a carriage return. There is no
    /// other escape sequence.
    ///
    /// ```text
    /// > PING\r
    /// < PONG\r
    /// ```
    ///
    /// Other lines are ignored, and so are a command without an answer and a second
    /// answer. A file with a mistake can thus give an empty script, for which
    /// [`assert_complete`](Self::assert_complete) succeeds. Compare
    /// [`writes`](Self::writes) with what you expect.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or is not UTF-8.
    pub fn from_fixture(path: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let content = std::fs::read_to_string(path)?;
        let mut mock = Self::new();
        let mut current_command: Option<Vec<u8>> = None;

        for line in content.lines() {
            if let Some(cmd) = line.strip_prefix("> ") {
                let bytes = cmd.replace("\\r", "\r").into_bytes();
                current_command = Some(bytes);
            } else if let Some(resp) = line.strip_prefix("< ") {
                let bytes = resp.replace("\\r", "\r").into_bytes();
                if let Some(cmd) = current_command.take() {
                    mock.exchanges.push_back((cmd, vec![MockRead::Data(bytes)]));
                }
            }
        }

        Ok(mock)
    }

    /// Add bytes to read that no command asked for.
    pub fn queue_read<'input, B: Into<Cow<'input, [u8]>>>(&mut self, data: B) {
        self.pending
            .push_back(MockRead::Data(data.into().into_owned()));
    }

    /// Add bytes to read that arrive after `delay`. The time begins with the first
    /// read that waits for them.
    ///
    /// If the clock cannot represent the end of the delay, that read returns
    /// [`std::io::ErrorKind::InvalidInput`].
    pub fn queue_read_delayed<'input, B: Into<Cow<'input, [u8]>>>(
        &mut self,
        data: B,
        delay: Duration,
    ) {
        self.pending.push_back(MockRead::Delayed {
            bytes: data.into().into_owned(),
            delay,
        });
    }

    /// Accept writes that are not in the script. They get no answer.
    ///
    /// A write that is the next step of the script still counts as this step.
    pub const fn expect_any_write(&mut self) {
        self.accept_any_write = true;
    }

    /// Let a read with nothing to return wait forever, instead of returning
    /// [`std::io::ErrorKind::WouldBlock`].
    ///
    /// A [`StreamAdapter`](crate::StreamAdapter) needs this, because it reads all
    /// the time and ends at an error. Once it owns the mock, nothing can be added
    /// to the script.
    pub const fn pend_when_empty(&mut self) {
        self.pend_when_empty = true;
    }

    /// Return all bytes that were written, one entry for each write, also those
    /// that the script did not expect.
    #[must_use]
    pub fn writes(&self) -> &[Vec<u8>] {
        &self.writes
    }

    /// Check that every expected write came.
    ///
    /// This says nothing about answers that were not read, writes that failed, or
    /// [`assert_reopen_script_complete`](Self::assert_reopen_script_complete).
    ///
    /// # Panics
    ///
    /// Panics if a step of the script is left.
    pub fn assert_complete(&self) {
        assert!(
            self.exchanges.is_empty(),
            "MockTransport has {} unconsumed exchange(s)",
            self.exchanges.len()
        );
    }

    /// Check that every result of [`expect_reopen`](Self::expect_reopen) was used.
    ///
    /// # Panics
    ///
    /// Panics if one is left.
    pub fn assert_reopen_script_complete(&self) {
        assert!(
            self.reopen_script.is_empty(),
            "MockTransport has {} unconsumed reopen outcome(s)",
            self.reopen_script.len()
        );
    }

    /// Copy as much of `data` as fits, and keep the rest for the next read.
    fn deliver_data(&mut self, data: &[u8], buf: &mut [u8]) -> Result<usize, TransportError> {
        let len = data.len().min(buf.len());
        let source = data.get(..len).ok_or_else(|| {
            TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "mock response prefix exceeded its source buffer",
            ))
        })?;
        let target = buf.get_mut(..len).ok_or_else(|| {
            TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "mock response prefix exceeded the caller's read buffer",
            ))
        })?;
        target.copy_from_slice(source);

        if let Some(remainder) = data.get(len..).filter(|remainder| !remainder.is_empty()) {
            self.pending.push_front(MockRead::Data(remainder.to_vec()));
        }
        Ok(len)
    }

    /// Take one write and add the answer of its step.
    fn write_exchange(&mut self, data: &[u8]) -> Result<(), TransportError> {
        tracing::debug!(bytes = data.len(), "mock: write");
        self.writes.push(data.to_vec());

        if self.accept_any_write {
            let matches_next_exchange = self
                .exchanges
                .front()
                .is_some_and(|(expected, _)| expected == data);
            if !matches_next_exchange {
                tracing::debug!("mock: accepting unscripted write (no response queued)");
                return Ok(());
            }
        }

        let (expected_cmd, response) = self.exchanges.pop_front().ok_or_else(|| {
            TransportError::Write(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "no more expected exchanges, but got write: {:?}",
                    String::from_utf8_lossy(data)
                ),
            ))
        })?;

        if data != expected_cmd {
            return Err(TransportError::Write(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "expected command {:?}, got {:?}",
                    String::from_utf8_lossy(&expected_cmd),
                    String::from_utf8_lossy(data)
                ),
            )));
        }

        tracing::debug!(reads = response.len(), "mock: read outcomes queued");
        self.pending.extend(response);
        Ok(())
    }
}

impl Default for MockTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for MockTransport {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        std::future::poll_fn(move |_| std::task::Poll::Ready(self.write_exchange(data)))
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if self.pending.is_empty() && self.pend_when_empty {
            tracing::debug!("mock: read pending forever (script exhausted)");
            std::future::pending::<()>().await;
        }
        // The entry stays in the queue during the delay, so that it is not lost when
        // this read is dropped.
        if let Some(MockRead::Delayed { delay, .. }) = self.pending.front() {
            let delay = *delay;
            let started = *self
                .delay_started
                .get_or_insert_with(tokio::time::Instant::now);
            let deadline = started.checked_add(delay).ok_or_else(|| {
                TransportError::Read(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "mock response delay exceeds the monotonic clock range",
                ))
            })?;
            tokio::time::sleep_until(deadline).await;
            self.delay_started = None;
            if let Some(MockRead::Delayed { bytes: data, .. }) = self.pending.pop_front() {
                let len = self.deliver_data(&data, buf)?;
                tracing::debug!(bytes = len, "mock: delayed read");
                return Ok(len);
            }
            // Not reached: the first entry is still the delayed one.
            return Ok(0);
        }

        let outcome = self.pending.pop_front().ok_or_else(|| {
            TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "no pending response; call write() first",
            ))
        })?;

        match outcome {
            MockRead::Data(response) => {
                let len = self.deliver_data(&response, buf)?;
                tracing::debug!(bytes = len, "mock: read");
                Ok(len)
            }
            MockRead::Delayed { .. } => {
                // Not reached: handled above.
                Ok(0)
            }
            MockRead::Eof => {
                tracing::debug!("mock: read EOF");
                Ok(0)
            }
            MockRead::Hang => {
                tracing::debug!("mock: read hanging forever");
                std::future::pending().await
            }
        }
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::poll_fn(move |_| {
            tracing::debug!("mock: closing transport");
            // The steps stay, for a test that connects again.
            self.pending.clear();
            self.delay_started = None;
            std::task::Poll::Ready(Ok(()))
        })
    }

    fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::poll_fn(move |_| {
            tracing::debug!("mock: reopen");
            std::task::Poll::Ready(self.reopen_script.pop_front().unwrap_or(Ok(())))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    /// Return `&buf[..n]` or an error if `n` exceeds buffer length.
    fn read_prefix(buf: &[u8], n: usize) -> Result<&[u8], BoxErr> {
        buf.get(..n)
            .ok_or_else(|| format!("read_prefix: len {n} exceeds buffer len {}", buf.len()).into())
    }

    #[tokio::test]
    async fn basic_exchange() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.write(b"ID\r").await?;
        let mut buf = [0u8; 64];
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"ID TH-D75\r");
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn streamed_owned_chunks_preserve_allocations_and_fifo_tails() -> TestResult {
        let command = b"ID\r".to_vec();
        let response = b"ID TH-D75\r".to_vec();
        let command_address = command.as_ptr();
        let response_address = response.as_ptr();
        let mut mock = MockTransport::new();
        mock.expect_reads(command, std::iter::once(response));
        let (queued_command, chunks) = mock.exchanges.front().ok_or("missing exchange")?;
        assert_eq!(queued_command.as_ptr(), command_address);
        let Some(MockRead::Data(chunk)) = chunks.first() else {
            return Err("missing owned response".into());
        };
        assert_eq!(chunk.as_ptr(), response_address);
        mock.write(b"ID\r").await?;
        let mut bytes = [0; 3];
        assert_eq!(mock.read(&mut bytes).await?, 3);
        assert_eq!(&bytes, b"ID ");
        let mut tail = [0; 16];
        let count = mock.read(&mut tail).await?;
        assert_eq!(read_prefix(&tail, count)?, b"TH-D75\r");
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn unexpected_command() {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let result = mock.write(b"FV\r").await;
        assert!(
            result.is_err(),
            "expected write to unexpected cmd to fail: {result:?}"
        );
    }

    #[tokio::test]
    async fn wildcard_writes_preserve_a_later_exact_exchange() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_any_write();
        mock.expect(b"ID\r", b"ID TH-D75\r");

        mock.write(b"write-only binary frame").await?;
        mock.write(b"another binary frame").await?;
        mock.write(b"ID\r").await?;

        let mut buffer = [0_u8; 64];
        let count = mock.read(&mut buffer).await?;
        assert_eq!(read_prefix(&buffer, count)?, b"ID TH-D75\r");
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn multiple_exchanges() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.000\r");

        mock.write(b"ID\r").await?;
        let mut buf = [0u8; 64];
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"ID TH-D75\r");

        mock.write(b"FV\r").await?;
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"FV 1.03.000\r");

        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn from_fixture_file() -> TestResult {
        let mut mock = MockTransport::from_fixture(Path::new("tests/fixtures/identify.txt"))?;

        mock.write(b"ID\r").await?;
        let mut buf = [0u8; 64];
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"ID TH-D75\r");

        mock.write(b"FV\r").await?;
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"FV 1.03.000\r");

        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn read_without_write_errors() {
        let mut mock = MockTransport::new();
        let mut buf = [0u8; 64];
        let result = mock.read(&mut buf).await;
        assert!(
            result.is_err(),
            "expected read-before-write to fail: {result:?}"
        );
    }

    #[tokio::test]
    async fn reads_preserve_data_that_does_not_fit_the_caller_buffer() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"abcdef");
        let mut buf = [0u8; 2];

        for expected in [b"ab".as_slice(), b"cd".as_slice(), b"ef".as_slice()] {
            let n = mock.read(&mut buf).await?;
            assert_eq!(read_prefix(&buf, n)?, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn delayed_reads_preserve_their_unread_suffix() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read_delayed(b"abcd", Duration::ZERO);
        let mut buf = [0u8; 3];

        let first = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, first)?, b"abc");
        let second = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, second)?, b"d");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn close_discards_the_canceled_reads_delay_clock() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read_delayed(b"old", Duration::from_millis(100));
        let mut buffer = [0_u8; 3];
        let result = tokio::time::timeout(Duration::from_millis(40), mock.read(&mut buffer)).await;
        assert!(result.is_err(), "the old response arrived before its delay");
        mock.close().await?;
        mock.queue_read_delayed(b"new", Duration::from_millis(100));

        let started = tokio::time::Instant::now();
        let count = mock.read(&mut buffer).await?;
        assert_eq!(count, buffer.len());
        assert_eq!(&buffer, b"new");
        assert_eq!(started.elapsed(), Duration::from_millis(100));
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn write_with_no_exchanges_errors() {
        let mut mock = MockTransport::new();
        let result = mock.write(b"ID\r").await;
        assert!(
            result.is_err(),
            "expected write with no expectations to fail: {result:?}"
        );
    }

    #[tokio::test]
    async fn default_creates_empty() {
        let mock = MockTransport::default();
        mock.assert_complete();
    }

    #[tokio::test]
    async fn close_drops_inflight_reads_but_keeps_script() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        // Consume the first write; its response is now in flight.
        mock.write(b"ID\r").await?;
        mock.close().await?;
        // The in-flight response died with the connection...
        let mut buf = [0u8; 32];
        let r = mock.read(&mut buf).await;
        assert!(
            matches!(r, Err(TransportError::Read(_))),
            "in-flight read should be gone, got {r:?}"
        );
        // ...but the next scripted exchange survives for post-reopen use.
        mock.write(b"FV\r").await?;
        let n = mock.read(&mut buf).await?;
        assert_eq!(read_prefix(&buf, n)?, b"FV 1.03\r");
        Ok(())
    }

    #[tokio::test]
    async fn default_reopen_is_unsupported() {
        struct Bare;
        impl Transport for Bare {
            fn write(&mut self, _d: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
                std::future::ready(Ok(()))
            }
            fn read(
                &mut self,
                _b: &mut [u8],
            ) -> impl Future<Output = Result<usize, TransportError>> {
                std::future::ready(Ok(0))
            }
            fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
                std::future::ready(Ok(()))
            }
        }
        let mut t = Bare;
        let r = t.reopen().await;
        assert!(
            matches!(r, Err(TransportError::ReopenUnsupported)),
            "expected ReopenUnsupported, got {r:?}"
        );
    }

    #[tokio::test]
    async fn unpolled_operations_preserve_exchanges_responses_and_reopen_results() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect_reopen(Err(TransportError::NotFound));

        drop(mock.write(b"ID\r"));
        mock.write(b"ID\r").await?;

        drop(mock.close());
        let mut bytes = [0; 32];
        let length = mock.read(&mut bytes).await?;
        assert_eq!(read_prefix(&bytes, length)?, b"ID TH-D75\r");

        drop(mock.reopen());
        std::assert_matches!(mock.reopen().await, Err(TransportError::NotFound));
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn mock_reopen_is_scriptable_fifo() {
        let mut mock = MockTransport::new();
        mock.expect_reopen(Err(TransportError::NotFound));
        mock.expect_reopen(Ok(()));
        let first = mock.reopen().await;
        assert!(
            matches!(first, Err(TransportError::NotFound)),
            "got {first:?}"
        );
        let second = mock.reopen().await;
        assert!(second.is_ok(), "got {second:?}");
        // A drained script defaults to success.
        let third = mock.reopen().await;
        assert!(third.is_ok(), "got {third:?}");
    }
}
