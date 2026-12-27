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

use std::ops::Range;
use std::time::Duration;

use super::{KEEP_ALIVE_INTERVAL, McpSession, SESSION_IDLE_LIMIT, may_have_expired};
use crate::error::{AckStage, Error, McpError, ProtocolError, TimeoutOperation};
use crate::protocol::mcp::{ACK, EXIT, HEADER_LEN, Header, HeaderCommand, NAK, regions};
use crate::types::{Address, Page};
use kenwood_transport::Transport;
use tokio::time::{Instant, timeout_at};

#[cfg(test)]
mod tests;

/// How long the radio may take to send a page. After that the session finds out
/// what was lost, and asks once more.
///
/// A radio took up to 230 ms, over USB and over Bluetooth.
pub const PAGE_ANSWER_TIME: Duration = Duration::from_millis(400);

/// How long the radio may take to answer a lone [`ACK`], which the session
/// sends when an answer is missing.
///
/// It answers at once, unless it waits for the rest of a request. The session
/// gives up when three have no answer, but after a write it goes on asking for
/// [`WRITE_ANSWER_TIME`].
pub const LONE_ACK_ANSWER_TIME: Duration = Duration::from_millis(200);

/// How long the radio may take in all to confirm that it has stored a write.
///
/// It takes some milliseconds, and now and then longer, because it tidies its
/// memory: up to 540 ms in more than 4,000 writes to a radio. A lone [`ACK`]
/// every [`KEEP_ALIVE_INTERVAL`] keeps the session alive meanwhile.
pub const WRITE_ANSWER_TIME: Duration = Duration::from_secs(10);

/// How many lone [`ACK`]s in a row the radio may leave without an answer. The
/// second one is a [`LONG_ACK`].
const LONE_ACKS: usize = 3;

/// A lone [`ACK`] at the end of the longest message that the panel passes on.
///
/// The radio ignores the zeros before it, or takes them for the bytes that it
/// still waits for. So it listens again to the message after this one.
pub(super) const LONG_ACK: [u8; 240] = {
    let mut message = [0; 240];
    message[239] = ACK;
    message
};

/// The most lone [`ACK`]s for one attempt to bring the radio back.
const LONE_ACKS_IN_ALL: usize = 8;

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
/// Bytes that are all equal go out as one, except in the start-up pictures.
pub(super) fn write_request(half: Page, data: &[u8]) -> Vec<u8> {
    let is_picture = regions::STARTUP_BITMAP.overlaps(half.region());
    match data {
        [fill, rest @ ..] if !is_picture && rest.iter().all(|byte| byte == fill) => {
            [&Header::fill_request(half)[..], &[*fill]].concat()
        }
        _ => [&Header::write_request(half)[..], data].concat(),
    }
}

/// The lone [`ACK`] that follows `unanswered` others.
const fn lone_ack(unanswered: usize) -> &'static [u8] {
    if unanswered == 1 { &LONG_ACK } else { &[ACK] }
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

/// A page that arrived.
#[derive(Debug, PartialEq, Eq)]
struct ReadPage {
    data: Vec<u8>,
    /// Whether an [`ACK`] came before it, which confirms an earlier write.
    after_ack: bool,
    /// Where it ends in the received bytes.
    end: usize,
}

impl PageAnswer {
    /// Take the answer to a request for `page` out of `received`.
    ///
    /// An [`ACK`] or a [`NAK`] before the page answers something that was sent
    /// before the request.
    fn find(received: &[u8], page: Page) -> Self {
        let start = received
            .iter()
            .take_while(|byte| matches!(**byte, ACK | NAK))
            .count();
        let (before, answer) = received.split_at(start);
        let Some(header) = answer.first_chunk::<HEADER_LEN>() else {
            return match answer.first() {
                None if before.contains(&NAK) => Self::Refused,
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
        let sent = match command {
            HeaderCommand::Write => page.len(),
            HeaderCommand::Fill => 1,
            HeaderCommand::Read => {
                return Self::Other(ProtocolError::UnexpectedPageResponse { command });
            }
        };
        let end = start + HEADER_LEN + sent;
        received
            .get(start + HEADER_LEN..end)
            .map_or(Self::Incomplete, |bytes| {
                Self::Page(ReadPage {
                    data: bytes.repeat(page.len() / sent),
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
    /// Ask for one page, and once more if it does not come properly.
    pub(super) async fn request_page(&mut self, page: Page) -> Result<Vec<u8>, Error> {
        self.begin();
        let read = match self.read_once(page).await {
            Err(error) if self.is_ready() => {
                tracing::debug!(%error, address = page.address().as_u32(), "asking for a page again");
                self.begin();
                self.read_once(page).await?
            }
            answer => answer?,
        };
        Ok(read.data)
    }

    /// Write `data` to a `half` that holds `old`, and wait until the radio has
    /// stored it.
    ///
    /// The bytes are sent once. When the radio does not confirm them in time, the
    /// half is read back: this is `Ok` if it does not hold `old` any more. So the
    /// caller has to compare what it holds in any case.
    ///
    /// After [`McpError::Refused`] and [`McpError::WriteNotTaken`] it holds `old`.
    pub(super) async fn write_half(
        &mut self,
        half: Page,
        old: &[u8],
        data: &[u8],
    ) -> Result<(), Error> {
        self.begin();
        self.radio.write_all(&write_request(half, data)).await?;
        let end = Instant::now() + WRITE_ANSWER_TIME;
        // Lone ACKs that are not answered yet, and whether the last one is.
        let mut asked: usize = 0;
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
                    listens = true;
                }
                Some(_) => {
                    garbled = true;
                    listens = self.resynchronize().await?;
                    self.radio.receive_buffer.clear();
                    asked = 0;
                }
                None if Instant::now() < end => {
                    self.radio.write_all(&[ACK]).await?;
                    asked += 1;
                    listens = false;
                }
                None if taken => {
                    tracing::debug!(
                        address = half.address().as_u32(),
                        "the confirmation of a write was lost"
                    );
                    break;
                }
                None => {
                    if listens {
                        self.radio.mark_mcp_ready();
                    }
                    return Err(self.no_answer(WRITE_CONFIRMATION, WRITE_ANSWER_TIME));
                }
            }
            if taken || !listens {
                continue;
            }
            // The radio listens, but the write is not confirmed. Either it has not got
            // the request, or it is still storing the bytes, or the answer was lost.
            match self.read_once(half).await {
                Ok(read) if read.data == old => return Err(not_written(half, refused)),
                Ok(read) if read.after_ack || garbled => break,
                Ok(_) => taken = true,
                Err(error @ Error::Transport(_)) => return Err(error),
                Err(error) => tracing::debug!(%error, "could not read a write back yet"),
            }
            self.radio.mark_mcp_uncertain();
        }
        while asked > 0 && self.next_byte(LONE_ACK_ANSWER_TIME).await? == Some(NAK) {
            asked -= 1;
        }
        self.radio.mark_mcp_ready();
        Ok(())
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
                Ok(Some(ACK)) | Err(_) => return Ok(true),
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
                    let exit = TimeoutOperation::Acknowledgement(AckStage::Exit);
                    return Err(self.no_answer(exit, SESSION_IDLE_LIMIT));
                }
                Ok(None) => {
                    tracing::debug!("the radio did not confirm the exit and fell silent");
                    return Ok(true);
                }
            }
        }
    }

    /// Bring the radio to where it waits for a request, and return whether it is
    /// there.
    ///
    /// The radio takes a lone [`ACK`] for the confirmation of a page, or for a byte
    /// that is missing in a request. So this goes on until it answers [`NAK`]. That
    /// answer is taken out of the receive buffer, and everything else that came
    /// stays there.
    pub(super) async fn resynchronize(&mut self) -> Result<bool, Error> {
        let mut start = self.radio.receive_buffer.len();
        let mut asked = 0;
        for _ in 0..LONE_ACKS_IN_ALL {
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
            let answer = self.received_from(start);
            if is_waiting(answer, asked) {
                let earlier = answer.len().saturating_sub(asked);
                self.radio.receive_buffer.truncate(start + earlier);
                self.radio.mark_mcp_ready();
                return Ok(true);
            }
            if !answer.is_empty() {
                start = self.radio.receive_buffer.len();
                asked = 0;
            } else if asked == LONE_ACKS {
                break;
            }
        }
        Ok(false)
    }

    /// Ask for one page. After an error, [`Self::is_ready`] says whether the radio
    /// waits for the next request.
    ///
    /// Bytes that came before stay, because they can confirm a write.
    async fn read_once(&mut self, page: Page) -> Result<ReadPage, Error> {
        self.radio.write_all(&Header::read_request(page)).await?;
        let end = Instant::now() + PAGE_ANSWER_TIME;
        while self.page_answer(page) == PageAnswer::Incomplete && self.received_until(end).await? {}
        let confirmed = if let PageAnswer::Page(read) = self.page_answer(page) {
            self.radio.write_all(&[ACK]).await?;
            let end = Instant::now() + LONE_ACK_ANSWER_TIME;
            while self.radio.receive_buffer.len() == read.end && self.received_until(end).await? {}
            if let Some(&(ACK | NAK)) = self.radio.receive_buffer.get(read.end) {
                drop(self.radio.receive_buffer.drain(..=read.end));
                self.radio.mark_mcp_ready();
                return Ok(read);
            }
            true
        } else {
            false
        };
        if !self.resynchronize().await? {
            let time = PAGE_ANSWER_TIME + LONE_ACK_ANSWER_TIME * 3;
            return Err(self.no_answer(TimeoutOperation::McpPage, time));
        }
        let answer = self.page_answer(page);
        let received = std::mem::take(&mut self.radio.receive_buffer);
        match answer {
            // The answer to a lone ACK could be the last byte of a page of which one
            // is missing. So it has to come behind the page.
            PageAnswer::Page(read) if confirmed || received.get(read.end) == Some(&ACK) => Ok(read),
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
        self.radio.mark_mcp_uncertain();
        self.radio.receive_buffer.clear();
    }

    fn page_answer(&mut self, page: Page) -> PageAnswer {
        PageAnswer::find(self.received_from(0), page)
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

    /// The error for a radio that answers nothing any more.
    fn no_answer(&self, operation: TimeoutOperation, timeout: Duration) -> Error {
        let silence = self.radio.silence;
        if may_have_expired(silence) {
            McpError::SessionExpired { silence }.into()
        } else {
            Error::Timeout { operation, timeout }
        }
    }
}

const fn refused(page: Page) -> McpError {
    McpError::Refused {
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
