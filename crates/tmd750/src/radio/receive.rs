//! What arrives from the radio: the replies to commands, the bytes of
//! programming mode, and the lines that the radio sends by itself.

use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::Instant;

use super::{
    MAX_CAT_LINE_BYTES, MAX_STALE_LINES, OUTPUT_LINES_KEPT, ProtocolState,
    REJECTION_SETTLE_COMMANDS, REPEAT_WINDOW, Radio, programming, unexpected,
};
use crate::error::{Error, McpError, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, LINE_TERMINATOR, Response};

/// How long each further piece of a line may take when the time for the line is
/// over and only a part of it has arrived.
const LINE_CONTINUATION_TIME: Duration = Duration::from_millis(100);

/// The wait for the reply to one request.
#[derive(Debug)]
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
    fn go_on(&mut self) -> Result<(), Error> {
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
    /// receiver, a packet that it received, or a waypoint.
    ///
    /// [`PcOutput`] says how to turn each of them on. The lines that came while a
    /// command waited for its reply are returned first. There is no time limit; for
    /// one, use `tokio::time::timeout`.
    ///
    /// ```no_run
    /// use kenwood_tmd750::UsbRadio;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?.connect().await?;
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
    /// Returns [`Error::Transport`] when the connection fails, and
    /// [`ProtocolError::CatLineTooLong`] when something else than lines arrives.
    /// The connection has ended after either. One that had ended before returns the
    /// [error of a command](Self#errors).
    pub async fn next_output(&mut self) -> Result<PcOutput, Error> {
        if let Some(output) = self.take_output() {
            return Ok(output);
        }
        self.receive_output().await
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
            if matches!(
                Response::from_bytes(&line),
                Ok(Response::Other { .. }) | Err(ProtocolError::NonAsciiLine { .. })
            ) {
                return Ok(PcOutput::Other(line));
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

    /// Read until a line answers `command`, which [`Self::send`] wrote.
    pub(super) async fn await_reply(
        &mut self,
        command: &Command,
        timeout: Duration,
    ) -> Result<Response, Error> {
        let mut wait = Wait::new(TimeoutOperation::Command(command.name()), timeout);
        let mut stale = 0;
        let mut unreadable = None;
        loop {
            let line = match self.reply_line(&mut wait).await {
                Ok(line) => line,
                Err(late @ Error::Timeout { .. }) => {
                    return Err(unreadable.map_or(late, Error::Protocol));
                }
                Err(error) => return Err(error),
            };
            let error = match Response::from_bytes(&line) {
                Ok(response) if command.correlates(&response) => {
                    if matches!(response, Response::Rejected) {
                        self.settle_commands = REJECTION_SETTLE_COMMANDS;
                    } else {
                        self.settle().await;
                        if command.sets_volume() {
                            self.settle_commands = self.settle_commands.max(1);
                        }
                    }
                    self.mark_cat_ready();
                    return Ok(response);
                }
                Ok(response) => unexpected(command.name(), &response),
                Err(error) if answers(&line, command) => {
                    let is_other_radio = matches!(error, ProtocolError::UnexpectedIdentity { .. });
                    if !command.is_write() && !is_other_radio {
                        self.settle().await;
                        self.mark_cat_ready();
                    }
                    return Err(error.into());
                }
                Err(error) => {
                    unreadable = Some(error.clone());
                    error.into()
                }
            };
            discarded(&line);
            stale += 1;
            if stale == MAX_STALE_LINES {
                return Err(error);
            }
            wait.go_on()?;
        }
    }

    /// Read the next line that the radio did not send by itself. Those that it did
    /// are kept for [`Self::next_output`].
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

    /// Read `len` bytes in programming mode. What has arrived beyond them stays for
    /// the next call, and so does everything when this future is dropped.
    ///
    /// When they do not come after a pause that may have ended the session, this is
    /// a [`McpError::SessionExpired`].
    pub(crate) async fn read_exact(
        &mut self,
        len: usize,
        operation: TimeoutOperation,
    ) -> Result<Vec<u8>, Error> {
        let timeout = self.timeout;
        tokio::time::timeout(timeout, async {
            while self.receive_buffer.len() < len {
                self.receive_more().await?;
            }
            Ok(self.receive_buffer.drain(..len).collect())
        })
        .await
        .map_err(|_| {
            if programming::may_have_expired(self.silence) {
                let silence = self.silence;
                McpError::SessionExpired { silence }.into()
            } else {
                Error::Timeout { operation, timeout }
            }
        })?
    }

    /// Discard what follows a reply that the radio may repeat, for
    /// [`REPEAT_WINDOW`]. A line that has begun by then is read to its end.
    ///
    /// This never fails: the next reading reports a fault of the connection.
    async fn settle(&mut self) {
        if self.settle_commands == 0 {
            return;
        }
        self.settle_commands -= 1;
        let end = Instant::now() + REPEAT_WINDOW;
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            let line = if remaining.is_zero() {
                self.received_line()
            } else {
                self.line_within(remaining).await
            };
            match line {
                Ok(Some(line)) => self.keep_or_discard(&line),
                Ok(None) => break,
                Err(_) => return,
            }
        }
        if !self.receive_buffer.is_empty() {
            match self.line_within(LINE_CONTINUATION_TIME).await {
                Ok(Some(line)) => self.keep_or_discard(&line),
                Ok(None) => self.receive_buffer.clear(),
                Err(_) => {}
            }
        }
    }

    fn keep_or_discard(&mut self, line: &[u8]) {
        if !self.keep_output(line) {
            discarded(line);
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
        loop {
            self.skip_line_feeds();
            let received = self.receive_buffer.len();
            match tokio::time::timeout(wait, self.next_line()).await {
                Ok(line) => return line.map(Some),
                Err(_) if self.receive_buffer.len() > received => wait = LINE_CONTINUATION_TIME,
                Err(_) => return Ok(None),
            }
        }
    }

    /// Wait for a line. What has arrived of it stays when this future is dropped.
    async fn next_line(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            if let Some(line) = self.received_line()? {
                return Ok(line);
            }
            self.receive_more().await?;
        }
    }

    /// Take the next line out of the received bytes, if all of it is there.
    fn received_line(&mut self) -> Result<Option<Vec<u8>>, Error> {
        self.skip_line_feeds();
        let end = self
            .receive_buffer
            .iter()
            .position(|byte| *byte == LINE_TERMINATOR);
        if end.unwrap_or(self.receive_buffer.len()) > MAX_CAT_LINE_BYTES {
            return Err(ProtocolError::CatLineTooLong {
                limit: MAX_CAT_LINE_BYTES,
            }
            .into());
        }
        Ok(end.map(|end| {
            let line = self.receive_buffer.drain(..end).collect();
            let _terminator = self.receive_buffer.pop_front();
            line
        }))
    }

    /// Drop the line feed that follows the carriage return of some lines. It is the
    /// first byte in front of the next one.
    fn skip_line_feeds(&mut self) {
        while self.receive_buffer.front() == Some(&b'\n') {
            let _line_feed = self.receive_buffer.pop_front();
        }
    }

    pub(super) async fn receive_more(&mut self) -> Result<(), Error> {
        let mut buffer = [0; 256];
        let count = self
            .transport
            .read(&mut buffer)
            .await
            .map_err(Error::Transport)?;
        if count == 0 {
            return Err(closed("connection closed while reading a radio reply"));
        }
        let chunk = buffer
            .get(..count)
            .ok_or_else(|| closed("transport returned more bytes than the buffer holds"))?;
        self.receive_buffer.extend(chunk);
        Ok(())
    }
}

/// Whether `line`, which cannot be read, is a whole reply to `command` all the
/// same, so that the next reply starts on its own line.
fn answers(line: &[u8], command: &Command) -> bool {
    line.strip_prefix(command.mnemonic().as_bytes())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b" "))
}

fn discarded(line: &[u8]) {
    tracing::debug!(line = %line.escape_ascii(), "discarded a line that answers no command");
}

fn closed(detail: &'static str) -> Error {
    Error::Transport(TransportError::Disconnected(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        detail,
    )))
}
