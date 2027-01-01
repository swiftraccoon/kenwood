//! The APRS messages that the radio received and sent, up to 100.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::aprs_messages::AprsMessages;
//!
//! fn show(memory: &Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     for message in AprsMessages::read(memory)?.iter() {
//!         println!("{} ({}): {}", message.callsign(), message.state(), message.text());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`TmD750::read_memory`] reads [`AprsMessages::regions`] from a radio. A
//! standard backup does not hold them. The file that the radio saves with Menu
//! 800 does.
//!
//! The list has the messages to the radio, to one of its groups and to all, and
//! those that somebody wrote at the radio. It has no acknowledgements and none
//! of the automatic answers of the radio. When it is full, a new message takes
//! the place of the oldest, but the radio refuses it while the oldest is a
//! message to the radio that nobody has read.
//!
//! # Sending a message
//!
//! [`AprsMessages::send`] adds a message that the radio transmits, repeats and
//! keeps in its list, like one that somebody writes there:
//!
//! ```no_run
//! use kenwood_tmd750::memory::aprs_messages::AprsMessages;
//! use kenwood_tmd750::types::AprsCallsign;
//! use kenwood_tmd750::{MemoryPart, TmD750};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut radio = TmD750::find()?;
//! let now = radio.connect().await?.get_real_time_clock().await?;
//! let to = AprsCallsign::new("W1AW-7")?;
//! let _report = radio
//!     .change_memory_with("before.d750", &[MemoryPart::ReceivedLists], move |memory| {
//!         let mut messages = AprsMessages::read(memory)?;
//!         messages.send(&to, "See you at eight", now)?;
//!         messages.store(memory)?;
//!         Ok(())
//!     })
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! A program that sends often transmits its own packets in
//! [KISS mode](crate::radio::kiss) instead, and repeats them itself.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x15080` | 100 | the slots of the messages, the newest first; `0xFF` for none |
//! | `0x150E4` | 1 | number of the next message that the radio sends; `0xFF` before the first |
//! | `0x1C000` | 100 × 128 | 100 slots |
//!
//! A slot. NUL fills the texts:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 1 | `0x19` received; `0x1C` received and read; `0x1D` sent |
//! | 1 | 9 | callsign with SSID of the other station |
//! | 10 | 8 | number of the message, or the digit or letter of a bulletin; `0xFF` for a query |
//! | 18 | 1 | received: `M` to the station, `B` bulletin, `G` to a group, `!` weather service; sent: the transmissions that are left, or `*` when it was acknowledged |
//! | 19 | 5 | the clock of the radio: year since 2000, month, day, hour, minute |
//! | 24 | 9 | group, filled with spaces |
//! | 33 | 67 | text |
//! | 100 | 28 | received: `0xFF`; sent: NUL |
//!
//! The record of a message that was taken out of the list stays in its slot.
//!
//! [`TmD750::read_memory`]: crate::TmD750::read_memory

use std::fmt;

pub use super::aprs_list::UnreadableRow;
use super::aprs_list::{Listed, name, text};
use super::record::{clock, clock_bytes, field, put};
use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::APRS_MESSAGES;
use crate::types::{AprsCallsign, RealTimeClock, Region};

#[cfg(test)]
#[path = "aprs_messages_tests.rs"]
mod tests;

/// The messages that the radio keeps.
pub const APRS_MESSAGE_CAPACITY: usize = 100;
/// The bytes of a stored message.
pub const APRS_MESSAGE_RECORD_SIZE: usize = 128;

const ORDER: Region = APRS_MESSAGES[0];
const RECORDS: Region = APRS_MESSAGES[1];
/// Where the order has the number of the next message, after its rows.
const NEXT_NUMBER: usize = 100;
/// The numbers of sent messages go from 0 to 99 and then begin again.
const NUMBERS: u8 = 100;

/// The first byte of a slot.
const UNREAD: u8 = 0x19;
const READ: u8 = 0x1C;
const SENT: u8 = 0x1D;
/// Where a slot has the kind of a received message, and what is left to do for
/// a sent one.
const KIND: usize = 18;

/// The transmissions of a new message.
const TRANSMISSIONS: u8 = 5;
/// What a message begins with that asks the other station for something. The
/// radio sends such a message once, and without a number.
const QUERIES: [&str; 6] = ["?APRS?", "?APRSP", "?APRSS", "?APRSM", "?APRST", "?APRSD"];

/// Whether a message came in or went out, and what became of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MessageState {
    /// It came in, and nobody has read it.
    Unread,
    /// It came in, and is marked as read.
    Read,
    /// The radio is sending it, until the other station acknowledges it or no
    /// transmission is left.
    Sending {
        /// The transmissions that are left. A new message has five.
        left: u8,
    },
    /// It went out, and the other station acknowledged it.
    Acknowledged,
    /// It went out, and the other station did not acknowledge it.
    NotAcknowledged,
    /// A number that this crate has no name for.
    Unnamed(u8),
}

impl fmt::Display for MessageState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unread => "unread",
            Self::Read => "read",
            Self::Sending { left } => return write!(formatter, "sending, {left} left"),
            Self::Acknowledged => "acknowledged",
            Self::NotAcknowledged => "not acknowledged",
            Self::Unnamed(number) => return write!(formatter, "state {number:#04X}"),
        })
    }
}

/// Whom a message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MessageKind {
    /// One station: this radio, or the one that this radio sent it to.
    Station,
    /// All stations: a bulletin or an announcement.
    Bulletin,
    /// A group, such as `QST`.
    Group,
    /// A warning of the weather service.
    WeatherService,
    /// A number that this crate has no name for.
    Unnamed(u8),
}

impl fmt::Display for MessageKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Station => "message",
            Self::Bulletin => "bulletin",
            Self::Group => "group message",
            Self::WeatherService => "weather warning",
            Self::Unnamed(number) => return write!(formatter, "kind {number:#04X}"),
        })
    }
}

/// A message that the radio received or sent.
///
/// Reading a list never fails because of a message: a field with bytes that
/// make no sense is `None` or has no name, and [`Self::to_bytes`] has the
/// bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AprsMessage {
    record: [u8; APRS_MESSAGE_RECORD_SIZE],
}

impl AprsMessage {
    /// The message that a slot with these bytes holds.
    #[must_use]
    pub const fn from_bytes(record: [u8; APRS_MESSAGE_RECORD_SIZE]) -> Self {
        Self { record }
    }

    /// The bytes of the message, as the radio stores them.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; APRS_MESSAGE_RECORD_SIZE] {
        self.record
    }

    /// Whether it came in or went out, and what became of it.
    #[must_use]
    pub const fn state(&self) -> MessageState {
        match (self.record[0], self.record[KIND]) {
            (UNREAD, _) => MessageState::Unread,
            (READ, _) => MessageState::Read,
            (SENT, b'*') => MessageState::Acknowledged,
            (SENT, 0) => MessageState::NotAcknowledged,
            (SENT, left) => MessageState::Sending { left },
            (other, _) => MessageState::Unnamed(other),
        }
    }

    /// Whom it is for.
    #[must_use]
    pub const fn kind(&self) -> MessageKind {
        match (self.record[0], self.record[KIND]) {
            (SENT, _) | (_, b'M') => MessageKind::Station,
            (_, b'B') => MessageKind::Bulletin,
            (_, b'G') => MessageKind::Group,
            (_, b'!') => MessageKind::WeatherService,
            (_, other) => MessageKind::Unnamed(other),
        }
    }

    /// The callsign with SSID of the station that a received message came from, or
    /// that a sent one is for.
    #[must_use]
    pub fn callsign(&self) -> String {
        text(&self.field::<9>(1))
    }

    /// The number that the sender gave the message, or the digit of a bulletin or
    /// the letter of an announcement.
    #[must_use]
    pub fn number(&self) -> Option<String> {
        name(&self.field::<8>(10))
    }

    /// The group that it is for, such as `QST`.
    #[must_use]
    pub fn group(&self) -> Option<String> {
        name(&self.field::<9>(24))
    }

    /// When it came in or was written, by the clock of the radio, to the minute.
    /// `None` if the clock was not set.
    #[must_use]
    pub fn time(&self) -> Option<RealTimeClock> {
        let [year, month, day, hour, minute] = self.field(19);
        clock([year, month, day, hour, minute, 0]).ok()
    }

    /// The text, up to 67 bytes.
    #[must_use]
    pub fn text(&self) -> String {
        text(&self.field::<67>(33))
    }

    /// The bytes to store in a slot that has `present` in the list of the memory.
    ///
    /// The radio transmits a message that has transmissions left. So only a `new`
    /// one keeps them, and the radio goes on with the one that is `present`. Any
    /// other has none left.
    fn over(&self, present: Option<&Self>, new: bool) -> [u8; APRS_MESSAGE_RECORD_SIZE] {
        if !matches!(self.state(), MessageState::Sending { .. }) {
            return self.record;
        }
        let unsent = |message: &Self| {
            let mut record = message.record;
            record[KIND] = 0;
            record
        };
        match present.filter(|present| unsent(present) == unsent(self)) {
            Some(present) => present.record,
            None if new => self.record,
            None => unsent(self),
        }
    }

    fn field<const N: usize>(&self, start: usize) -> [u8; N] {
        field(&self.record, start)
    }
}

impl fmt::Debug for AprsMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AprsMessage")
            .field("callsign", &self.callsign())
            .field("kind", &self.kind())
            .field("state", &self.state())
            .field("number", &self.number())
            .field("group", &self.group())
            .field("time", &self.time())
            .field("text", &self.text())
            .finish_non_exhaustive()
    }
}

/// The messages that the radio received and sent, the newest first. The default
/// is an empty list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AprsMessages {
    listed: Listed<AprsMessage>,
    /// The number of the next message to send.
    next_number: u8,
    /// The slots of the messages that [`Self::send`] has added.
    new: Vec<u8>,
}

/// Why [`AprsMessages::send`] does not add a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SendMessageError {
    /// The text is empty, too long, or has a character that an APRS message cannot
    /// hold.
    #[error("{text:?} is not 1 to 67 ASCII characters, none of them {{, | or ~")]
    InvalidText {
        /// The text.
        text: String,
    },
    /// The list has 100 messages, and nobody has read the oldest one, which is to
    /// this radio. The radio takes no message then either.
    #[error("the list is full, and nobody has read its oldest message")]
    Full,
}

impl AprsMessages {
    /// Where the messages are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        APRS_MESSAGES.to_vec()
    }

    /// Read the messages.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let (order, records) = (memory.bytes(ORDER)?, memory.bytes(RECORDS)?);
        let [next_number] = field(order, NEXT_NUMBER);
        Ok(Self {
            listed: Listed::read(order, records, AprsMessage::from_bytes),
            next_number: if next_number < NUMBERS {
                next_number
            } else {
                0
            },
            new: Vec::new(),
        })
    }

    /// How many messages there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.listed.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }

    /// The messages, the newest first.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = &AprsMessage> + ExactSizeIterator + Clone {
        self.listed.iter()
    }

    /// The message with this number, counted from 0 for the newest.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&AprsMessage> {
        self.listed.get(index)
    }

    /// The rows of the stored order that name no message.
    #[must_use]
    pub fn unreadable(&self) -> &[UnreadableRow] {
        self.listed.unreadable()
    }

    /// The radio transmits it: add a message to the station `to`, which becomes
    /// the newest of the list.
    ///
    /// Nobody has to press PTT. The radio sends the message by itself when the
    /// [stored](Self::store) list is written, it has started again and its TNC is
    /// in APRS mode: once a minute until the other station acknowledges it, five
    /// times at most. This call is the permission for that. It needs none of
    /// [those for settings](crate::settings#values-that-need-a-permission).
    ///
    /// When the list is read again, [`AprsMessage::state`] says what became of the
    /// message.
    ///
    /// `now` is the time of the radio's clock, which
    /// [`Radio::get_real_time_clock`](crate::Radio::get_real_time_clock) reads. A
    /// message that is five minutes old when the radio starts is not sent, nor is
    /// one from the future.
    ///
    /// A `text` that begins with a query of APRS, such as `?APRSP` for the position
    /// of the other station, is sent once. No station acknowledges it.
    ///
    /// Firmware 1.02 soon stops sending when two messages are waiting. With it, add
    /// the next one when the last is acknowledged or five minutes old.
    ///
    /// This was tried with firmware 1.02 and 1.03 in an emulator.
    ///
    /// # Errors
    ///
    /// Returns [`SendMessageError`]; the list then stays as it was.
    #[doc(alias = "Position Request")]
    #[doc(alias = "RE-TX")]
    pub fn send(
        &mut self,
        to: &AprsCallsign,
        text: &str,
        now: RealTimeClock,
    ) -> Result<(), SendMessageError> {
        let fits = (1..=67).contains(&text.len());
        let is_allowed = |byte| matches!(byte, b' '..=b'}') && !matches!(byte, b'{' | b'|');
        if !fits || !text.bytes().all(is_allowed) {
            let text = text.to_owned();
            return Err(SendMessageError::InvalidText { text });
        }

        let mut record = [0; APRS_MESSAGE_RECORD_SIZE];
        let [year, month, day, hour, minute, _second] = clock_bytes(now);
        put(&mut record, 0, &[SENT]);
        put(&mut record, 1, to.as_str().as_bytes());
        put(&mut record, KIND + 1, &[year, month, day, hour, minute]);
        put(&mut record, 33, text.as_bytes());
        let mut next_number = self.next_number;
        if QUERIES.iter().any(|query| text.starts_with(query)) {
            put(&mut record, 10, &[0xFF; 8]);
            put(&mut record, KIND, &[1]);
        } else {
            put(&mut record, 10, next_number.to_string().as_bytes());
            put(&mut record, KIND, &[TRANSMISSIONS]);
            next_number = (next_number + 1) % NUMBERS;
        }

        let may_go = |oldest: &AprsMessage| {
            oldest.state() != MessageState::Unread || oldest.kind() != MessageKind::Station
        };
        let added = self.listed.add(AprsMessage { record }, may_go);
        let slot = added.ok_or(SendMessageError::Full)?;
        self.next_number = next_number;
        self.new.push(slot);
        Ok(())
    }

    /// Mark the message with this number, counted from 0 for the newest, as read
    /// or as unread. Returns `false`, and changes nothing, for one that the radio
    /// sent and past the last message.
    ///
    /// A full list takes new messages again when its oldest one is read.
    #[doc(alias = "UNREAD")]
    pub fn set_read(&mut self, index: usize, is_read: bool) -> bool {
        match self.listed.get_mut(index) {
            Some(message) if matches!(message.record[0], UNREAD | READ) => {
                message.record[0] = if is_read { READ } else { UNREAD };
                true
            }
            _ => false,
        }
    }

    /// Take out the message with this number, counted from 0 for the newest.
    /// Returns `None` past the last message.
    pub fn remove(&mut self, index: usize) -> Option<AprsMessage> {
        self.listed.remove(index)
    }

    /// Take out all messages, also those that nobody has read.
    pub fn clear(&mut self) {
        self.listed.clear();
    }

    /// Store the messages in place of those that `memory` holds.
    ///
    /// The record of a message that was taken out stays in the memory until the
    /// radio needs its slot, as when somebody clears a message at the radio. A
    /// list that was not changed alters no byte. In a changed one, an
    /// [unreadable row](Self::unreadable) is dropped.
    ///
    /// Only a message from [`Self::send`] is sent by this. Any other one that is
    /// [`MessageState::Sending`] becomes [`MessageState::NotAcknowledged`]. When
    /// the list in `memory` has the same message in the same slot, the message
    /// keeps the state that it has there.
    ///
    /// This takes the list, because each store can send its new messages. A second
    /// one would send a message again that the radio has sent and dropped from its
    /// list since. For the next change, [read](Self::read) the list again. Clone it
    /// to send the messages with another radio too.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold the messages; it then stays
    /// as it was.
    pub fn store(self, memory: &mut Configuration) -> Result<(), NotRead> {
        let present = Self::read(memory)?;
        if present == self {
            return Ok(());
        }
        let order = memory.bytes_mut(ORDER)?;
        self.listed.write_order(order);
        if !self.new.is_empty() {
            put(order, NEXT_NUMBER, &[self.next_number]);
        }
        self.write_records(memory, &present)
    }

    /// Do with the messages in the list of `restored` what [`Self::store`] does,
    /// for a radio that holds `current`: none of them is sent again.
    pub(super) fn stop_sending(
        restored: &mut Configuration,
        current: &Configuration,
    ) -> Result<(), NotRead> {
        Self::read(restored)?.write_records(restored, &Self::read(current)?)
    }

    /// Put each message into its slot of a radio that has `present` in its list.
    fn write_records(&self, memory: &mut Configuration, present: &Self) -> Result<(), NotRead> {
        let records = memory.bytes_mut(RECORDS)?;
        self.listed.write_records(records, |slot, message| {
            message.over(present.listed.in_slot(slot), self.new.contains(&slot))
        });
        Ok(())
    }
}
