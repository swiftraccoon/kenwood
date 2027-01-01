//! What arrives from the radio: the replies to commands, the bytes of
//! programming mode, and what the radio sends by itself.

use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::Instant;

use super::{MAX_CAT_LINE_BYTES, OUTPUT_LINES_KEPT, ProtocolState, Radio, Transmission};
use crate::error::{Error, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{LINE_TERMINATOR, Response};

/// How long each further piece of a line may take when the time for the line is
/// over and only a part of it has arrived.
const LINE_CONTINUATION_TIME: Duration = Duration::from_millis(100);

/// How many bytes such pieces may have together. Every reply is shorter, and
/// D-STAR data can come without an end.
const LATE_BYTES: usize = 128;

/// How many bytes stay when so much D-STAR data has come without a line end
/// that it is cut. The beginning of a reply can be in them.
const KEPT_AT_A_CUT: usize = 256;

/// The wait for the reply to one request.
#[derive(Debug, Clone)]
pub(super) struct Wait {
    operation: TimeoutOperation,
    started: Instant,
    timeout: Duration,
    /// How many lines were read after the time was over.
    late: usize,
}

impl Wait {
    pub(super) fn new(operation: TimeoutOperation, timeout: Duration) -> Self {
        Self {
            operation,
            started: Instant::now(),
            timeout,
            late: 0,
        }
    }

    /// Take up a wait whose future was dropped. What has arrived since then is
    /// read, also when the time is over.
    pub(super) fn resumed(mut self) -> Self {
        let least = self.started.elapsed() + LINE_CONTINUATION_TIME;
        self.timeout = self.timeout.max(least);
        self
    }

    /// The next `time` of this wait, or `None` when no more than that is left.
    pub(super) fn part(&self, time: Duration) -> Option<Self> {
        let timeout = self.started.elapsed() + time;
        (timeout < self.timeout).then(|| Self {
            timeout,
            ..self.clone()
        })
    }

    fn remaining(&self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }

    const fn error(&self) -> Error {
        Error::Timeout {
            operation: self.operation,
            timeout: self.timeout,
        }
    }

    /// Go on after a line that is no reply. What has arrived by the end of the time
    /// is still read, but not without end.
    pub(super) fn go_on(&mut self) -> Result<(), Error> {
        if self.remaining().is_zero() {
            self.late += 1;
        }
        if self.late > OUTPUT_LINES_KEPT {
            return Err(self.error());
        }
        Ok(())
    }
}

impl<T: Transport> Radio<T> {
    /// Wait for the next line that the radio sends by itself: the data of its GPS
    /// receiver, a packet that it received, a waypoint, or the data of a D-STAR
    /// call.
    ///
    /// [`PcOutput`] says how to turn each of them on. The lines that came while a
    /// command waited for its reply are returned first. There is no time limit; for
    /// one, use `tokio::time::timeout`.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?.connect().await?;
    /// loop {
    ///     println!("{}", radio.next_output().await?);
    /// }
    /// # }
    /// ```
    ///
    /// # Cancellation safety
    ///
    /// The future may be dropped at any time, as `tokio::select!` does. No line is
    /// lost.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] when the connection fails, which ends it. When
    /// a command before was not answered, this returns the
    /// [error of a command](Self#errors).
    pub async fn next_output(&mut self) -> Result<PcOutput, Error> {
        if self.transmission == Transmission::EndOwed || self.output.is_empty() {
            self.ready().await?;
        }
        match self.take_output() {
            Some(output) => Ok(output),
            None => self.receive_output().await,
        }
    }

    /// [`Self::next_output`] without the lines that came before.
    pub(super) async fn receive_output(&mut self) -> Result<PcOutput, Error> {
        self.require_cat()?;
        loop {
            let line = match self.next_line().await {
                Ok(line) => line,
                Err(error) => {
                    self.protocol_state = ProtocolState::CatUncertain;
                    return Err(error);
                }
            };
            if let Some(output) = PcOutput::from_line(&line) {
                return Ok(output);
            }
            if is_dv_data(&Response::from_bytes(&line)) {
                return Ok(PcOutput::DvData(line));
            }
            discarded(&line);
        }
    }

    /// Take the oldest line that came while a command waited for its reply, without
    /// waiting for one.
    ///
    /// The last [`OUTPUT_LINES_KEPT`] are kept.
    pub fn take_output(&mut self) -> Option<PcOutput> {
        self.output.pop_front()
    }

    /// Take what has arrived so far, without waiting for more. Called before a
    /// request, so that nothing of it is taken for the answer.
    ///
    /// What the radio sent by itself is kept for [`Self::next_output`], and the
    /// rest is discarded. A line that is still coming in stays. A read that finds
    /// nothing is dropped, so a transport that writes down each read when it ends
    /// has no record of that one.
    pub(super) async fn take_arrived(&mut self) {
        // The runtime looks at the port when this task lets others run.
        tokio::task::yield_now().await;
        for _ in 0..OUTPUT_LINES_KEPT {
            // After an error, the request or its answer fails, too.
            let read = tokio::time::timeout(Duration::ZERO, self.receive_more()).await;
            if !matches!(read, Ok(Ok(()))) {
                break;
            }
        }
        while let Some(line) = self.received_line() {
            if line.is_empty() || self.keep_output(&line) {
                continue;
            }
            if is_dv_data(&Response::from_bytes(&line)) {
                self.keep(PcOutput::DvData(line));
            } else {
                discarded(&line);
            }
        }
    }

    /// Read the next line that is not certain to be one that the radio sent by
    /// itself. Those that are certain are kept for [`Self::next_output`].
    pub(super) async fn reply_line(&mut self, wait: &mut Wait) -> Result<Vec<u8>, Error> {
        loop {
            let line = self
                .line_within(wait.remaining())
                .await?
                .ok_or_else(|| wait.error())?;
            if !line.is_empty() && !self.keep_output(&line) {
                return Ok(line);
            }
            wait.go_on()?;
        }
    }

    /// Keep `line` when the radio sent it by itself.
    fn keep_output(&mut self, line: &[u8]) -> bool {
        PcOutput::from_line(line)
            .map(|output| self.keep(output))
            .is_some()
    }

    /// Keep `output` for [`Self::next_output`], in the place of the oldest one when
    /// there are too many.
    pub(super) fn keep(&mut self, output: PcOutput) {
        if self.output.len() == OUTPUT_LINES_KEPT {
            tracing::debug!("dropped the oldest line that the radio sent by itself");
            let _oldest = self.output.pop_front();
        }
        self.output.push_back(output);
    }

    /// Wait up to `wait` for a line, or return `None`.
    ///
    /// The time is for the beginning of a line. One that is coming in is read to
    /// its end: a caller that was busy elsewhere may find that the time has passed
    /// and only a part of the reply is read so far. A part that stays without its
    /// end is left for the next call.
    async fn line_within(&mut self, mut wait: Duration) -> Result<Option<Vec<u8>>, Error> {
        let mut most = usize::MAX;
        loop {
            self.skip_line_feeds();
            let before = self.receive_buffer.len();
            if let Ok(line) = tokio::time::timeout(wait, self.next_line()).await {
                return line.map(Some);
            }
            let received = self.receive_buffer.len();
            if received == before || received > most {
                return Ok(None);
            }
            most = most.min(received + LATE_BYTES);
            wait = LINE_CONTINUATION_TIME;
        }
    }

    /// Wait for a line. What has arrived of it stays when this future is dropped.
    async fn next_line(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            if let Some(line) = self.received_line() {
                return Ok(line);
            }
            self.receive_more().await?;
        }
    }

    /// Take the next line out of the received bytes, if all of it is there.
    ///
    /// More bytes without a line end than a line can have are D-STAR data. They are
    /// taken like a line, except for the last ones.
    fn received_line(&mut self) -> Option<Vec<u8>> {
        self.skip_line_feeds();
        let end = self
            .receive_buffer
            .iter()
            .position(|byte| *byte == LINE_TERMINATOR);
        let received = self.receive_buffer.len();
        if end.is_none() && received > MAX_CAT_LINE_BYTES {
            let data = self.receive_buffer.drain(..received - KEPT_AT_A_CUT);
            return Some(data.collect());
        }
        let line = self.receive_buffer.drain(..end?).collect();
        let _terminator = self.receive_buffer.pop_front();
        Some(line)
    }

    /// Drop the line feed that follows the carriage return of some lines. It is the
    /// first byte in front of the next one.
    fn skip_line_feeds(&mut self) {
        while self.receive_buffer.front() == Some(&b'\n') {
            let _line_feed = self.receive_buffer.pop_front();
        }
    }

    /// Wait for more bytes and add them to the received ones.
    pub(super) async fn receive_more(&mut self) -> Result<(), Error> {
        let mut buffer = [0; 256];
        let received = match self.transport.read(&mut buffer).await {
            Ok(0) => Err(closed("connection closed while reading a radio reply")),
            Ok(count) => buffer
                .get(..count)
                .ok_or_else(|| closed("transport returned more bytes than the buffer holds")),
            Err(error) => Err(error),
        };
        let received = received.map_err(|error| self.failed(error))?;
        self.receive_buffer.extend(received);
        Ok(())
    }
}

/// Whether a line is D-STAR data, because it does not begin like the reply to
/// any command. `read` is what [`Response::from_bytes`] makes of it.
pub(super) const fn is_dv_data(read: &Result<Response, ProtocolError>) -> bool {
    matches!(
        read,
        Ok(Response::Other { .. }) | Err(ProtocolError::NonAsciiLine { .. })
    )
}

pub(super) fn discarded(line: &[u8]) {
    tracing::debug!(line = %line.escape_ascii(), "discarded a line that answers no command");
}

fn closed(detail: &'static str) -> TransportError {
    TransportError::Disconnected(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        detail,
    ))
}
