//! The exchanges of a session, and what each does when something is lost on the
//! way.
//!
//! What the radio does decides how. This was tried with firmware 1.02 and 1.03
//! running in an emulator:
//!
//! - It answers a lone [`ACK`] with [`NAK`] while it waits for a request.
//! - After a page it takes only an [`ACK`], which it answers with another one,
//!   or the [`EXIT`].
//! - It completes a request of which bytes are missing with the next ones that
//!   come.
//! - It ignores a message in which a byte is missing. If that message had only
//!   one byte, such as an [`ACK`] or the [`EXIT`], it also ignores the next 250
//!   bytes or so.
//! - While it stores a write, it answers every other request, and a read
//!   already gets the new bytes. It confirms the write when that is stored.
//!
//! So a lone [`ACK`] shows whether the radio still listens and brings it to
//! where it waits for a request, and only reading back shows what became of a
//! write.
//!
//! The radio also stays in programming mode as long as it gets a lone [`ACK`]
//! now and then. So a connection that holds the answers back for some seconds
//! does not end the session.

use std::ops::Range;
use std::time::Duration;

use super::{KEEP_ALIVE_INTERVAL, McpSession, SESSION_IDLE_LIMIT, may_have_expired, whole_millis};
use crate::error::{AckStage, Error, McpError, ProtocolError, TimeoutOperation};
use crate::protocol::mcp::{ACK, EXIT, HEADER_LEN, Header, HeaderCommand, NAK};
use crate::types::{Address, Page};
use kenwood_transport::Transport;
use tokio::time::{Instant, timeout_at};

#[cfg(test)]
mod tests;

/// How long the radio may take to send a page. After that the session finds out
/// what was lost, and asks again.
///
/// A radio took up to 230 ms, over USB and over Bluetooth.
pub const PAGE_ANSWER_TIME: Duration = Duration::from_millis(400);

/// How long the radio may take to answer a lone [`ACK`], which the session
/// sends when an answer is missing.
///
/// It answers at once, unless it waits for the rest of a request. The session
/// goes on asking for [`ANSWER_LIMIT`].
pub const LONE_ACK_ANSWER_TIME: Duration = Duration::from_millis(200);

/// How long the radio may take in all to answer, before the session gives up.
///
/// It confirms a write after some milliseconds, and now and then later, because
/// it tidies its memory: after up to 540 ms in more than 4,000 writes to a
/// radio. After a start it gives no start-up picture for a while, because the
/// operation panel holds them: a radio with firmware 1.03 was asked for up to
/// 4.5 seconds. The connection can hold an answer back, too. The lone [`ACK`]s
/// that the session sends keep the radio in programming mode meanwhile.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// How many lone [`ACK`]s bring a radio back that hears them, whatever it waits
/// for. The second of them is a [`LONG_ACK`].
const LONE_ACKS: usize = 3;

/// How long these take together.
pub(super) const ROUND: Duration = Duration::from_millis(600);

/// A lone [`ACK`] at the end of the longest message that the panel passes on.
///
/// The radio ignores the zeros before it, or takes them for the bytes that it
/// still waits for. So it listens again to the message after this one.
pub(super) const LONG_ACK: [u8; 240] = {
    let mut message = [0; 240];
    message[239] = ACK;
    message
};

/// How often something else than the [`NAK`] of a radio that waits for a
/// request may come while it is brought back.
const UNCLEAR_ANSWERS: usize = 8;

/// The pause after which an answer counts as complete.
const QUIET: Duration = Duration::from_millis(50);

/// How often the exit is sent to a radio that goes on waiting for a request.
const EXITS: usize = 3;

/// What is missing when the radio does not confirm a write.
const WRITE_CONFIRMATION: TimeoutOperation = TimeoutOperation::Acknowledgement(AckStage::PageWrite);

/// The bytes of a page that go out in one request.
///
/// The panel passes at most 240 bytes on at a time, and the radio does not say
/// that it got only a part of a request. So a request has to be shorter. Every
/// page is divided at this byte, also when few bytes change. In an emulator the
/// firmware takes these parts of all pages of settings and lists, and of the
/// pages of each picture that were tried.
const HALF: usize = 128;

/// The halves of `page`, with the place of their bytes in it. A page of at most
/// 128 bytes has one.
pub(super) fn halves(page: Page) -> impl Iterator<Item = (Page, Range<usize>)> {
    [0..HALF.min(page.len()), HALF..page.len()]
        .into_iter()
        .filter(|range| !range.is_empty())
        .map(move |range| {
            let half = u32::try_from(range.start)
                .ok()
                .and_then(|offset| Address::new(page.address().as_u32() + offset).ok())
                .and_then(|address| Page::new(address, range.len()).ok())
                .unwrap_or_else(|| unreachable!("the half of a page lies in the memory"));
            (half, range)
        })
}

/// The request that writes `data` to `half`.
///
/// This is never a [fill](Header::fill_request), also when all bytes are equal.
/// The radio would carry out one whose length arrives too long, and say
/// nothing. For a write it waits then until the bytes that are missing have
/// come.
pub(super) fn write_request(half: Page, data: &[u8]) -> Vec<u8> {
    [&Header::write_request(half)[..], data].concat()
}

/// The lone [`ACK`] that follows `unanswered` others.
pub(super) const fn lone_ack(unanswered: usize) -> &'static [u8] {
    if unanswered % LONE_ACKS == 1 {
        &LONG_ACK
    } else {
        &[ACK]
    }
}

/// What came after a request for a page.
#[derive(Debug, PartialEq, Eq)]
enum PageAnswer {
    /// Nothing, or only the beginning of the page.
    Incomplete,
    /// The page.
    Page(ReadPage),
    /// The radio refused the request.
    Refused,
    /// Something else.
    Other(ProtocolError),
}

/// Whether a page holds the lone [`ACK`]s that were sent because no answer came
/// to an earlier request for it.
///
/// With another first byte that is a request to write or to fill the page. The
/// radio takes the lone ACKs after it for the bytes of the page, and does not
/// refuse them.
fn holds_lone_acks(data: &[u8]) -> bool {
    let sent = (0..).flat_map(lone_ack).take(data.len());
    data.iter().all(|byte| *byte == ACK) || data.iter().eq(sent)
}

/// A page that arrived.
#[derive(Debug, PartialEq, Eq)]
struct ReadPage {
    data: Vec<u8>,
    /// Whether one byte came for all of them.
    is_fill: bool,
    /// Whether an [`ACK`] came before it, which confirms an earlier write.
    after_ack: bool,
    /// Where it ends in the received bytes.
    end: usize,
}

impl PageAnswer {
    /// Take the answer to a request for `page` out of `received`.
    ///
    /// An [`ACK`] or a [`NAK`] before the page answers something that was sent
    /// before the request. While nothing else comes, up to `late` of the NAKs can
    /// do so, and one more is a refusal.
    fn find(received: &[u8], page: Page, late: usize) -> Self {
        let start = received
            .iter()
            .take_while(|byte| matches!(**byte, ACK | NAK))
            .count();
        let (before, answer) = received.split_at(start);
        let Some(header) = answer.first_chunk::<HEADER_LEN>() else {
            let mut refusals = before.iter().filter(|byte| **byte == NAK);
            let is_refused = refusals.nth(late).is_some();
            return match answer.first() {
                None if is_refused => Self::Refused,
                None => Self::Incomplete,
                Some(first) => HeaderCommand::try_from(*first)
                    .map_or_else(Self::Other, |_command| Self::Incomplete),
            };
        };
        let command = match Header::decode(header) {
            Ok(decoded) if decoded.page() == page => decoded.command(),
            Ok(_) => {
                return Self::Other(ProtocolError::HeaderEcho {
                    expected: Header::read_request(page),
                    actual: *header,
                });
            }
            Err(error) => return Self::Other(error),
        };
        let is_fill = command == HeaderCommand::Fill;
        let sent = if is_fill { 1 } else { page.len() };
        let end = start + HEADER_LEN + sent;
        // One ACK follows a page. More bytes than that after a fill are those of a
        // page whose first byte has changed on its way.
        if command == HeaderCommand::Read || is_fill && received.len() > end + 1 {
            return Self::Other(ProtocolError::UnexpectedPageResponse { command });
        }
        received
            .get(start + HEADER_LEN..end)
            .map_or(Self::Incomplete, |bytes| {
                Self::Page(ReadPage {
                    data: bytes.repeat(page.len() / sent),
                    is_fill,
                    after_ack: before.contains(&ACK),
                    end,
                })
            })
    }
}

/// Whether `answer` ends with the [`NAK`] of a radio that waits for a request.
///
/// It is what came after `asked` lone [`ACK`]s, each of which the radio answers
/// with one byte. One more can answer something from before.
fn is_waiting(answer: &[u8], asked: usize) -> bool {
    answer.last() == Some(&NAK)
        && answer.len() <= asked + 1
        && answer.iter().all(|byte| matches!(*byte, ACK | NAK))
}

impl<T: Transport> McpSession<'_, T> {
    /// Ask for one page, and again if it does not come properly: for
    /// [`ANSWER_LIMIT`] while nothing whole comes, and once more after another
    /// answer.
    ///
    /// `None` is returned when `should_stop` says so. That is asked before each
    /// request, but not after one with which the radio may have changed the page:
    /// then the page has to show that first.
    pub(super) async fn request_page(
        &mut self,
        page: Page,
        mut should_stop: impl FnMut() -> bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let first = Instant::now();
        let mut took_lone_acks = false;
        let mut was_answered = false;
        while took_lone_acks || !should_stop() {
            self.begin();
            let sent = Instant::now();
            // A radio that has given the session up does not come back.
            let limit = if may_have_expired(self.radio.silence) {
                ROUND
            } else {
                ANSWER_LIMIT
            };
            match self.read_once(page, limit).await {
                Ok(Some(read)) if took_lone_acks && holds_lone_acks(&read.data) => {
                    return Err(damaged(page).into());
                }
                Ok(Some(read)) => return Ok(Some(read.data)),
                Ok(None) => return Err(self.give_up(TimeoutOperation::McpPage, sent).await),
                Err(error) if !self.is_ready() => return Err(error),
                Err(Error::Timeout { .. }) if first.elapsed() >= ANSWER_LIMIT => {
                    return Err(timed_out(TimeoutOperation::McpPage, first));
                }
                Err(Error::Timeout { .. }) => {}
                Err(error) if was_answered => return Err(error),
                Err(error) => {
                    tracing::debug!(%error, "another answer than the page came");
                    was_answered = true;
                }
            }
            tracing::debug!(address = page.address().as_u32(), "asking for a page again");
            took_lone_acks |= self.unrefused > 0;
        }
        Ok(None)
    }

    /// Write `data` to a `half` that holds `old`, and wait until the radio has
    /// stored it. If the radio does not get the bytes, they are sent once more.
    ///
    /// `Ok` does not say what the half holds now, so the caller has to compare it.
    /// The value is whether the radio may have taken lone [`ACK`]s for the last
    /// bytes of the request.
    ///
    /// After [`McpError::Refused`] and [`McpError::WriteNotTaken`] the half holds
    /// `old`.
    pub(super) async fn write_half(
        &mut self,
        half: Page,
        old: &[u8],
        data: &[u8],
    ) -> Result<bool, Error> {
        match self.write_once(half, old, data).await {
            Err(error @ Error::Mcp(McpError::Refused { .. } | McpError::WriteNotTaken { .. })) => {
                tracing::debug!(%error, "writing once more");
                self.write_once(half, old, data).await
            }
            written => written,
        }
    }

    /// [`Self::write_half`] with one attempt.
    ///
    /// When the radio does not confirm the bytes in time, the half is read back:
    /// this is `Ok` if it does not hold `old` any more.
    async fn write_once(&mut self, half: Page, old: &[u8], data: &[u8]) -> Result<bool, Error> {
        self.begin();
        self.radio.write_all(&write_request(half, data)).await?;
        let sent = Instant::now();
        let end = sent + ANSWER_LIMIT;
        // Lone ACKs that are not answered yet, and how many of them were sent since
        // the last answer.
        let mut asked: usize = 0;
        let mut in_a_row = 0;
        let mut listens = false;
        let mut refused = false;
        let mut garbled = false;
        let mut taken = false;
        loop {
            match self.next_byte(KEEP_ALIVE_INTERVAL).await? {
                Some(ACK) => break,
                Some(NAK) => {
                    refused |= asked == 0;
                    asked = asked.saturating_sub(1);
                    in_a_row = 0;
                    listens = true;
                }
                Some(_) => {
                    garbled = true;
                    let left = end.saturating_duration_since(Instant::now());
                    listens = self.resynchronize(left).await?;
                    self.radio.receive_buffer.clear();
                    asked = 0;
                    in_a_row = 0;
                }
                None if Instant::now() < end => {
                    self.radio.write_all(lone_ack(in_a_row)).await?;
                    asked += 1;
                    in_a_row += 1;
                    listens = false;
                }
                None if taken => {
                    tracing::debug!(
                        address = half.address().as_u32(),
                        "the confirmation of a write was lost"
                    );
                    break;
                }
                None if listens => {
                    self.radio.mark_mcp_ready();
                    return Err(timed_out(WRITE_CONFIRMATION, sent));
                }
                None => return Err(self.give_up(WRITE_CONFIRMATION, sent).await),
            }
            if taken || !listens {
                continue;
            }
            // The radio listens, but the write is not confirmed. Either it has not got
            // the request, or it is still storing the bytes, or the answer was lost.
            match self.read_once(half, ROUND).await {
                Ok(Some(read)) if read.data == old => return Err(not_written(half, refused)),
                Ok(Some(read)) if read.after_ack || garbled => break,
                Ok(Some(_)) => taken = true,
                Ok(None) => listens = false,
                Err(error @ Error::Transport(_)) => return Err(error),
                Err(error) => tracing::debug!(%error, "could not read a write back yet"),
            }
            self.radio.mark_mcp_uncertain();
        }
        while asked > 0 && self.next_byte(LONE_ACK_ANSWER_TIME).await? == Some(NAK) {
            asked -= 1;
        }
        self.radio.mark_mcp_ready();
        Ok(asked > 0)
    }

    /// End programming mode. A radio that has not got the request is asked again.
    pub(super) async fn end(&mut self) -> Result<(), Error> {
        for _ in 0..EXITS {
            self.begin();
            self.radio.write_all(&[EXIT]).await?;
            if self.has_ended().await? {
                self.radio.mark_retired();
                return Ok(());
            }
            self.radio.mark_mcp_ready();
        }
        Err(ProtocolError::MissingAck {
            stage: AckStage::Exit,
            byte: NAK,
        }
        .into())
    }

    /// Whether the radio leaves programming mode after the [`EXIT`] that was sent.
    ///
    /// It confirms the exit at once and starts again. From then on it answers
    /// nothing, and its USB port disappears. A radio that has not got the exit
    /// answers a lone [`ACK`] with [`NAK`]. One that is silent for
    /// [`SESSION_IDLE_LIMIT`] has left programming mode, or given it up.
    async fn has_ended(&mut self) -> Result<bool, Error> {
        let sent = Instant::now();
        let mut asked = 0;
        let mut end = sent + LONE_ACK_ANSWER_TIME;
        loop {
            match self.next_byte_until(end).await {
                Ok(Some(ACK)) => {
                    self.radio.mark_mcp_ended();
                    return Ok(true);
                }
                Err(_) => return Ok(true),
                Ok(Some(NAK)) if asked > 0 => return Ok(false),
                Ok(Some(_)) => {}
                Ok(None) if asked < LONE_ACKS => {
                    if self.radio.write_all(lone_ack(asked)).await.is_err() {
                        return Ok(true);
                    }
                    asked += 1;
                    end = if asked < LONE_ACKS {
                        Instant::now() + LONE_ACK_ANSWER_TIME
                    } else {
                        sent + SESSION_IDLE_LIMIT
                    };
                }
                Ok(None) if may_have_expired(self.radio.silence) => {
                    let silence = self.radio.silence;
                    return Err(McpError::SessionExpired { silence }.into());
                }
                Ok(None) => {
                    tracing::debug!("the radio did not confirm the exit and fell silent");
                    return Ok(true);
                }
            }
        }
    }

    /// Bring the radio to where it waits for a request, and return whether it is
    /// there. It is given up when it answers nothing for `limit`, of which at least
    /// a whole [`ROUND`] is taken.
    ///
    /// The radio takes a lone [`ACK`] for the confirmation of a page, or for a byte
    /// that is missing in a request. So this goes on until it answers [`NAK`]. That
    /// answer is taken out of the receive buffer, and everything else that came
    /// stays there. How many lone ACKs had another answer or none is kept.
    pub(super) async fn resynchronize(&mut self, limit: Duration) -> Result<bool, Error> {
        let mut start = self.radio.receive_buffer.len();
        self.unrefused = 0;
        for _ in 0..=UNCLEAR_ANSWERS {
            let mut asked = 0;
            let given_up = Instant::now() + limit.max(ROUND);
            while self.received_from(start).is_empty() {
                if Instant::now() >= given_up {
                    return Ok(false);
                }
                self.radio.write_all(lone_ack(asked)).await?;
                asked += 1;
                let latest = Instant::now() + LONE_ACK_ANSWER_TIME;
                let mut end = latest;
                while self.received_until(end).await? {
                    let answer = self.received_from(start);
                    if answer.len() == asked && answer.iter().all(|byte| *byte == NAK) {
                        break;
                    }
                    end = latest.min(Instant::now() + QUIET);
                }
            }
            let answer = self.received_from(start);
            let refusals = answer.iter().rev().take_while(|byte| **byte == NAK);
            let unrefused = asked.saturating_sub(refusals.count());
            let waits = is_waiting(answer, asked);
            let earlier = answer.len().saturating_sub(asked);
            self.unrefused += unrefused;
            if waits {
                self.radio.receive_buffer.truncate(start + earlier);
                self.radio.mark_mcp_ready();
                return Ok(true);
            }
            start = self.radio.receive_buffer.len();
        }
        Ok(false)
    }

    /// End a session with a radio that has answered nothing since `sent`, and
    /// return the error for that.
    ///
    /// The [`EXIT`] is sent without counting on an answer. The radio leaves
    /// programming mode with it if only its answers do not arrive, and nobody has
    /// to turn it off. It does not take the byte for a part of a request, because
    /// the lone [`ACK`]s before it have completed any that was not whole.
    pub(super) async fn give_up(&mut self, operation: TimeoutOperation, sent: Instant) -> Error {
        if let Err(error) = self.radio.write_all(&[EXIT]).await {
            tracing::debug!(%error, "the last exit was not sent");
        }
        let silence = self.radio.silence;
        if may_have_expired(silence) {
            return McpError::SessionExpired { silence }.into();
        }
        timed_out(operation, sent)
    }

    /// Ask for one page. Returns `None` when the radio answers nothing more; it is
    /// asked for `limit`. After an error, [`Self::is_ready`] says whether it waits
    /// for the next request.
    ///
    /// Bytes that came before stay, because they can confirm a write.
    async fn read_once(&mut self, page: Page, limit: Duration) -> Result<Option<ReadPage>, Error> {
        // The answers to lone ACKs that were sent before can still come.
        let late = self.unrefused;
        self.radio.write_all(&Header::read_request(page)).await?;
        let end = Instant::now() + PAGE_ANSWER_TIME;
        while self.page_answer(page, late) == PageAnswer::Incomplete
            && self.received_until(end).await?
        {}
        let confirmed = if let PageAnswer::Page(read) = self.page_answer(page, late) {
            self.radio.write_all(&[ACK]).await?;
            let end = Instant::now() + LONE_ACK_ANSWER_TIME;
            while self.radio.receive_buffer.len() == read.end && self.received_until(end).await? {}
            if !read.is_fill
                && let Some(&(ACK | NAK)) = self.radio.receive_buffer.get(read.end)
            {
                drop(self.radio.receive_buffer.drain(..=read.end));
                self.unrefused = 0;
                self.radio.mark_mcp_ready();
                return Ok(Some(read));
            }
            true
        } else {
            false
        };
        if !self.resynchronize(limit).await? {
            return Ok(None);
        }
        let answer = self.page_answer(page, late);
        let received = std::mem::take(&mut self.radio.receive_buffer);
        match answer {
            // The answer to a lone ACK could be the last byte of a page of which one
            // is missing. So it has to come behind the page.
            PageAnswer::Page(read) if confirmed || received.get(read.end) == Some(&ACK) => {
                Ok(Some(read))
            }
            PageAnswer::Refused => Err(refused(page).into()),
            PageAnswer::Other(error) => Err(error.into()),
            PageAnswer::Page(_) | PageAnswer::Incomplete => Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout: PAGE_ANSWER_TIME,
            }),
        }
    }

    /// Begin an exchange. What is left over from the one before is dropped.
    fn begin(&mut self) {
        self.radio.silence = self.radio.last_mcp_exchange().elapsed();
        self.radio.mark_mcp_uncertain();
        self.radio.receive_buffer.clear();
    }

    /// What came after a request for `page` when up to `late` refusals can be from
    /// before it.
    fn page_answer(&mut self, page: Page, late: usize) -> PageAnswer {
        PageAnswer::find(self.received_from(0), page, late)
    }

    /// The received bytes that were not taken yet, without the first `start`.
    fn received_from(&mut self, start: usize) -> &[u8] {
        let received = self.radio.receive_buffer.make_contiguous();
        received.get(start..).unwrap_or_default()
    }

    /// Take the next byte, or return `None` when none comes within `time`.
    async fn next_byte(&mut self, time: Duration) -> Result<Option<u8>, Error> {
        self.next_byte_until(Instant::now() + time).await
    }

    /// Take the next byte, or return `None` when none has come by `end`.
    async fn next_byte_until(&mut self, end: Instant) -> Result<Option<u8>, Error> {
        while self.radio.receive_buffer.is_empty() {
            if !self.received_until(end).await? {
                return Ok(None);
            }
        }
        Ok(self.radio.receive_buffer.pop_front())
    }

    /// Wait for more bytes, and return `false` when none have come by `end`.
    pub(super) async fn received_until(&mut self, end: Instant) -> Result<bool, Error> {
        timeout_at(end, self.radio.receive_more())
            .await
            .map_or(Ok(false), |received| received.map(|()| true))
    }
}

/// The error for a request that has no answer since it was `sent`.
fn timed_out(operation: TimeoutOperation, sent: Instant) -> Error {
    Error::Timeout {
        operation,
        timeout: whole_millis(sent.elapsed()),
    }
}

const fn refused(page: Page) -> McpError {
    McpError::Refused {
        address: page.address().as_u32(),
        len: page.len(),
    }
}

/// The error for a request for `page` that the radio got in another form.
pub(super) const fn damaged(page: Page) -> McpError {
    McpError::DamagedRequest {
        address: page.address().as_u32(),
        len: page.len(),
    }
}

/// The error for a `half` that still holds its old bytes.
fn not_written(half: Page, was_refused: bool) -> Error {
    if was_refused {
        return refused(half).into();
    }
    McpError::WriteNotTaken {
        address: half.address().as_u32(),
        len: half.len(),
    }
    .into()
}
