//! The voice messages that somebody recorded at the radio (Menu 310): their names,
//! and whether and how fast the radio repeats them.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::voice_message::{VoiceMessageNumber, VoiceMessages};
//!
//! fn name_the_first(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut messages = VoiceMessages::read(memory)?;
//!     let first = messages.get_mut(VoiceMessageNumber::One);
//!     first.ok_or("nothing is recorded")?.set_name("CQ CONTEST".parse()?);
//!     messages.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! Only the radio records a message. The sound is in a memory that programming
//! mode does not reach, so no backup of this crate has it. A standard backup holds
//! what this module reads.
//!
//! # Stored format
//!
//! Four records of 32 bytes from `0x4CE00` on:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 15 | name, a [`StoredText`] |
//! | 15 | 1 | Repeat: 0 off, 1 on |
//! | 16 | 1 | Repeat Interval in seconds, 0 to 60; the radio takes 10 for a greater number |
//! | 17 | 1 | length of the recording in seconds; `0xFF` for none |
//! | 18 | 14 | `0xFF` |
//!
//! When the radio is turned on, it empties every record without a recording.

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::types::Region;

const RECORDS: Region = Region::const_new(0x4_CE00, 0x4_CE80);
const RECORD_SIZE: usize = 32;
/// The bytes of a name.
const NAME_SIZE: usize = 15;
const REPEAT: usize = 15;
const INTERVAL: usize = 16;
const LENGTH: usize = 17;
/// The bytes that this module changes: all before the length.
const CHANGEABLE: usize = LENGTH;
/// The length of a message that is not recorded.
const NOT_RECORDED: u8 = 0xFF;

/// One of the four voice messages. It is shown as the settings name it:
/// `Voice Message 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VoiceMessageNumber {
    /// The first. It has room for 30 seconds, the others for 15.
    One,
    /// The second.
    Two,
    /// The third.
    Three,
    /// The fourth.
    Four,
}

impl VoiceMessageNumber {
    /// All four.
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Three, Self::Four];
}

impl fmt::Display for VoiceMessageNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::One => "Voice Message 1",
            Self::Two => "Voice Message 2",
            Self::Three => "Voice Message 3",
            Self::Four => "Voice Message 4",
        })
    }
}

/// How often the radio transmits a message after one press of \[SEND\].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceRepeat {
    /// Once.
    Once,
    /// **Again after each interval, until somebody presses the PTT key.**
    TransmitUntilStopped,
}

/// The pause between two transmissions of a repeated message: 0 to 60 seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoiceRepeatInterval(u8);

checked_integer_traits!(VoiceRepeatInterval, u8, seconds, VoiceMessageError);
forward_formats!(VoiceRepeatInterval, seconds: Display);

impl VoiceRepeatInterval {
    /// The interval of a new message: 10 seconds.
    pub const DEFAULT: Self = Self(10);
    const LONGEST: u8 = 60;

    /// The interval with this many seconds.
    ///
    /// # Errors
    ///
    /// Returns [`VoiceMessageError::IntervalOutOfRange`] above 60.
    pub const fn new(seconds: u8) -> Result<Self, VoiceMessageError> {
        if seconds <= Self::LONGEST {
            Ok(Self(seconds))
        } else {
            Err(VoiceMessageError::IntervalOutOfRange { seconds })
        }
    }

    /// The seconds.
    #[must_use]
    pub const fn seconds(self) -> u8 {
        self.0
    }
}

impl Default for VoiceRepeatInterval {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A voice message that is recorded.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct VoiceMessage {
    record: [u8; RECORD_SIZE],
}

impl VoiceMessage {
    /// The name, which can be empty.
    #[must_use]
    pub fn name(&self) -> StoredText<NAME_SIZE> {
        self.stored_name().unwrap_or_default()
    }

    /// Change the name.
    pub fn set_name(&mut self, name: StoredText<NAME_SIZE>) {
        for (stored, byte) in self.record.iter_mut().zip(name.as_bytes()) {
            *stored = *byte;
        }
    }

    /// Whether the radio repeats the message.
    #[must_use]
    pub const fn repeat(&self) -> VoiceRepeat {
        match self.record[REPEAT] {
            0 => VoiceRepeat::Once,
            _ => VoiceRepeat::TransmitUntilStopped,
        }
    }

    /// Say whether the radio repeats the message.
    ///
    /// **With [`VoiceRepeat::TransmitUntilStopped`], one press of a key at the
    /// radio makes it transmit again and again.** Nothing is transmitted by this
    /// call or by storing the messages.
    pub const fn set_repeat(&mut self, repeat: VoiceRepeat) {
        self.record[REPEAT] = match repeat {
            VoiceRepeat::Once => 0,
            VoiceRepeat::TransmitUntilStopped => 1,
        };
    }

    /// The pause between two transmissions of a repeated message.
    #[must_use]
    pub const fn repeat_interval(&self) -> VoiceRepeatInterval {
        match self.record[INTERVAL] {
            seconds @ 0..=VoiceRepeatInterval::LONGEST => VoiceRepeatInterval(seconds),
            _ => VoiceRepeatInterval::DEFAULT,
        }
    }

    /// Change the pause between two transmissions of a repeated message.
    pub const fn set_repeat_interval(&mut self, interval: VoiceRepeatInterval) {
        self.record[INTERVAL] = interval.0;
    }

    /// How long the recording is, in seconds.
    #[must_use]
    pub const fn length_seconds(&self) -> u8 {
        self.record[LENGTH]
    }

    const fn is_recorded(&self) -> bool {
        self.record[LENGTH] != NOT_RECORDED
    }

    fn stored_name(&self) -> Result<StoredText<NAME_SIZE>, StoredTextError> {
        let (name, _) = self
            .record
            .split_first_chunk()
            .unwrap_or_else(|| unreachable!("a record begins with a name"));
        StoredText::from_bytes(*name)
    }
}

impl fmt::Debug for VoiceMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VoiceMessage")
            .field("name", &self.name().to_string())
            .field("repeat", &self.repeat())
            .field("repeat_interval", &self.repeat_interval())
            .field("length_seconds", &self.length_seconds())
            .finish_non_exhaustive()
    }
}

/// The four voice messages of the radio.
///
/// Only a message that is recorded is given out, so no other can be changed.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct VoiceMessages {
    messages: [VoiceMessage; 4],
}

impl VoiceMessages {
    /// Where the messages are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![RECORDS]
    }

    /// Read the messages. One with a name that is no text is in
    /// [`Self::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`VoiceMessageError::NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, VoiceMessageError> {
        let (records, _none) = memory.bytes(RECORDS)?.as_chunks();
        let mut records = records.iter();
        Ok(Self {
            messages: std::array::from_fn(|_| {
                let record = records.next();
                let record = record.unwrap_or_else(|| unreachable!("the region has four records"));
                VoiceMessage { record: *record }
            }),
        })
    }

    /// The recorded messages, each with its number.
    pub fn iter(&self) -> impl Iterator<Item = (VoiceMessageNumber, &VoiceMessage)> + Clone {
        let messages = VoiceMessageNumber::ALL.into_iter().zip(&self.messages);
        messages.filter(|(_, message)| message.is_recorded() && message.stored_name().is_ok())
    }

    /// A message, or `None` if it is not recorded or cannot be read.
    #[must_use]
    pub fn get(&self, number: VoiceMessageNumber) -> Option<&VoiceMessage> {
        let mut messages = self.iter();
        messages.find_map(|(other, message)| (other == number).then_some(message))
    }

    /// A message, to change it, or `None` if it is not recorded or cannot be read.
    pub fn get_mut(&mut self, number: VoiceMessageNumber) -> Option<&mut VoiceMessage> {
        let _message = self.get(number)?;
        let mut messages = VoiceMessageNumber::ALL.into_iter().zip(&mut self.messages);
        messages.find_map(|(other, message)| (other == number).then_some(message))
    }

    /// The recorded messages whose name is no text, each as a
    /// [`VoiceMessageError::Entry`]. [`Self::store`] keeps their bytes.
    pub fn unreadable(&self) -> impl Iterator<Item = VoiceMessageError> {
        let messages = VoiceMessageNumber::ALL.into_iter().zip(&self.messages);
        let recorded = messages.filter(|(_, message)| message.is_recorded());
        recorded.filter_map(|(number, message)| {
            let source = message.stored_name().err()?;
            Some(VoiceMessageError::Entry { number, source })
        })
    }

    /// Store the names, Repeat and the intervals.
    ///
    /// The lengths are not changed, and neither is a message that `memory` has as
    /// not recorded.
    ///
    /// # Errors
    ///
    /// Returns [`VoiceMessageError::NotRead`] when `memory` does not hold the
    /// messages; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), VoiceMessageError> {
        let (records, _none) = memory.bytes_mut(RECORDS)?.as_chunks_mut::<RECORD_SIZE>();
        for (stored, message) in records.iter_mut().zip(&self.messages) {
            if message.is_recorded() && stored[LENGTH] != NOT_RECORDED {
                let changed = message.record.iter().take(CHANGEABLE);
                for (stored, byte) in stored.iter_mut().zip(changed) {
                    *stored = *byte;
                }
            }
        }
        Ok(())
    }
}

impl fmt::Debug for VoiceMessages {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

/// Why the voice messages cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum VoiceMessageError {
    /// The messages were not read from the radio.
    #[error("the voice messages were not read: {0}")]
    NotRead(#[from] NotRead),
    /// The name of a message is no text.
    #[error("{number}: {source}")]
    Entry {
        /// The message.
        number: VoiceMessageNumber,
        /// What is wrong with its name.
        #[source]
        source: StoredTextError,
    },
    /// An interval is longer than 60 seconds.
    #[error("the repeat interval of a voice message is 0 to 60 seconds, not {seconds}")]
    IntervalOutOfRange {
        /// The seconds.
        seconds: u8,
    },
}

#[cfg(test)]
mod tests {
    use super::super::configuration::fixture;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Message 1 with 12 seconds, no message 2, message 3 with a name that is no
    /// text, and message 4 without a name and with an interval of 200 seconds.
    fn memory() -> Result<Configuration, Box<dyn std::error::Error>> {
        let mut memory = fixture::standard(0x5A)?;
        for (number, name, settings) in [
            (0, &b"CQ CONTEST"[..], [1, 20, 12]),
            (1, b"", [0xFF, 0xFF, 0xFF]),
            (2, b"\x07", [0, 10, 3]),
            (3, b"", [0, 200, 15]),
        ] {
            let mut record = [0xFF; RECORD_SIZE];
            let name = name.iter().copied().chain(std::iter::repeat(0));
            let bytes = name.take(NAME_SIZE).chain(settings);
            for (stored, byte) in record.iter_mut().zip(bytes) {
                *stored = byte;
            }
            memory.put(0x4_CE00 + 32 * number, &record)?;
        }
        Ok(memory)
    }

    #[test]
    fn a_recorded_message_is_read() -> TestResult {
        let messages = VoiceMessages::read(&memory()?)?;
        let numbers: Vec<_> = messages.iter().map(|(number, _)| number).collect();
        assert_eq!(numbers, [VoiceMessageNumber::One, VoiceMessageNumber::Four]);
        let first = messages.get(VoiceMessageNumber::One).ok_or("message 1")?;
        assert_eq!(first.name().to_string(), "CQ CONTEST");
        assert_eq!(first.repeat(), VoiceRepeat::TransmitUntilStopped);
        assert_eq!(first.repeat_interval().seconds(), 20);
        assert_eq!(first.length_seconds(), 12);
        let fourth = messages.get(VoiceMessageNumber::Four).ok_or("message 4")?;
        assert_eq!(fourth.name(), StoredText::EMPTY);
        assert_eq!(fourth.repeat(), VoiceRepeat::Once);
        assert_eq!(
            fourth.repeat_interval(),
            VoiceRepeatInterval::DEFAULT,
            "the radio takes ten seconds for 200"
        );
        assert_eq!(fourth.length_seconds(), 15);
        Ok(())
    }

    #[test]
    fn a_message_without_a_recording_cannot_be_changed() -> TestResult {
        let mut messages = VoiceMessages::read(&memory()?)?;
        assert_eq!(messages.get(VoiceMessageNumber::Two), None);
        assert_eq!(messages.get_mut(VoiceMessageNumber::Two), None);
        Ok(())
    }

    #[test]
    fn a_change_alters_only_the_bytes_of_its_message() -> TestResult {
        let mut memory = memory()?;
        let mut expected = memory.clone();
        let mut messages = VoiceMessages::read(&memory)?;
        messages.store(&mut memory)?;
        assert!(memory == expected, "an unchanged list alters no byte");
        let fourth = messages.get_mut(VoiceMessageNumber::Four);
        let fourth = fourth.ok_or("message 4")?;
        fourth.set_name("QRZ?".parse()?);
        fourth.set_repeat(VoiceRepeat::TransmitUntilStopped);
        fourth.set_repeat_interval(VoiceRepeatInterval::new(60)?);
        messages.store(&mut memory)?;
        expected.put(0x4_CE60, b"QRZ?")?;
        expected.put(0x4_CE6F, &[1, 60])?;
        assert!(memory == expected, "the length and the rest stay");
        Ok(())
    }

    #[test]
    fn a_message_that_the_memory_has_not_recorded_stays_empty() -> TestResult {
        let messages = VoiceMessages::read(&memory()?)?;
        let mut later = memory()?;
        // Message 1 was erased, and message 4 was recorded anew with 9 seconds.
        later.put(0x4_CE00, &[0; 15])?;
        later.put(0x4_CE0F, &[0xFF; 17])?;
        later.put(0x4_CE71, &[9])?;
        let expected = later.clone();
        messages.store(&mut later)?;
        assert!(
            later == expected,
            "no record of message 1, and the new length"
        );
        Ok(())
    }

    #[test]
    fn a_name_that_is_no_text_is_named_and_kept() -> TestResult {
        let messages = VoiceMessages::read(&memory()?)?;
        assert_eq!(messages.get(VoiceMessageNumber::Three), None);
        let reasons: Vec<String> = messages
            .unreadable()
            .map(|error| error.to_string())
            .collect();
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        assert!(
            reasons
                .iter()
                .all(|reason| reason.starts_with("Voice Message 3: stored text [07, 00,")),
            "{reasons:?}"
        );
        Ok(())
    }

    #[test]
    fn an_interval_has_at_most_sixty_seconds() {
        let result = VoiceRepeatInterval::new(61);
        assert_eq!(
            result,
            Err(VoiceMessageError::IntervalOutOfRange { seconds: 61 })
        );
    }
}
