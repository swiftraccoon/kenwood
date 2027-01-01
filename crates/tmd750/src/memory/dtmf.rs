//! The channels of the automatic dialer: the DTMF memory (Menu 163) and the
//! `EchoLink` memory (Menu 164).
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::dtmf::{DtmfChannel, DtmfMemories, EchoLinkMemoryEntry};
//!
//! fn store_two_nodes(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut memories = DtmfMemories::read(memory)?;
//!     let by_number = EchoLinkMemoryEntry::new("W1AW-L", "123456")?;
//!     let by_callsign = EchoLinkMemoryEntry::new("W1AW", "")?;
//!     memories.set_echolink(DtmfChannel::new(1)?, by_number);
//!     memories.set_echolink(DtmfChannel::new(2)?, by_callsign);
//!     memories.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! Each memory has ten channels with a name and a code, which the radio sends
//! as DTMF tones. An `EchoLink` channel can have a name alone: the radio then
//! sends the callsign in it as the command Connect by Call, `C`, two digits for
//! each character and `#`. It stops at a character that is no letter or digit.
//! What it does with a DTMF channel that has a name alone is unknown.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x40` | 10 × 16 | codes of the DTMF memory |
//! | `0x100` | 10 × 16 | names of the DTMF memory |
//! | `0x200` | 10 × 8 | codes of the `EchoLink` memory |
//! | `0x250` | 10 × 8 | names of the `EchoLink` memory |
//!
//! A name is a [`StoredText`]. A code has the characters `0` to `9`, `A` to
//! `D`, `*` and `#`, and a space for a pause, and is filled with NUL. A channel
//! without a name and a code is unused.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::types::Region;

#[cfg(test)]
#[path = "dtmf_tests.rs"]
mod tests;

/// The channels of each memory.
pub const DTMF_MEMORY_CHANNELS: usize = 10;
/// The bytes of a name and of a code of the DTMF memory.
pub const DTMF_FIELD_SIZE: usize = 16;
/// The bytes of a name and of a code of the `EchoLink` memory.
pub const ECHOLINK_FIELD_SIZE: usize = 8;

/// A channel of the DTMF memory: a name and a code of up to 16 characters.
pub type DtmfMemoryEntry = DtmfEntry<DTMF_FIELD_SIZE>;
/// A channel of the `EchoLink` memory: a name and a code of up to 8 characters,
/// such as a callsign and the number of a node.
pub type EchoLinkMemoryEntry = DtmfEntry<ECHOLINK_FIELD_SIZE>;

/// Which of the two memories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DtmfMemoryKind {
    /// The DTMF memory (Menu 163).
    Dtmf,
    /// The `EchoLink` memory (Menu 164).
    EchoLink,
}

impl DtmfMemoryKind {
    /// Both memories.
    pub const ALL: [Self; 2] = [Self::Dtmf, Self::EchoLink];

    /// The codes of its channels.
    const fn codes(self) -> Region {
        match self {
            Self::Dtmf => Region::const_new(0x40, 0xE0),
            Self::EchoLink => Region::const_new(0x200, 0x250),
        }
    }

    /// The names of its channels.
    const fn names(self) -> Region {
        match self {
            Self::Dtmf => Region::const_new(0x100, 0x1A0),
            Self::EchoLink => Region::const_new(0x250, 0x2A0),
        }
    }
}

impl fmt::Display for DtmfMemoryKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Dtmf => "DTMF memory",
            Self::EchoLink => "EchoLink memory",
        })
    }
}

/// The number of a channel, `CH0` to `CH9`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DtmfChannel(u8);

checked_integer_traits!(DtmfChannel, u8, index, DtmfMemoryError);

impl DtmfChannel {
    /// All ten.
    pub const ALL: [Self; DTMF_MEMORY_CHANNELS] = [
        Self(0),
        Self(1),
        Self(2),
        Self(3),
        Self(4),
        Self(5),
        Self(6),
        Self(7),
        Self(8),
        Self(9),
    ];

    /// The channel with this number.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::ChannelOutOfRange`] above 9.
    pub const fn new(index: u8) -> Result<Self, DtmfMemoryError> {
        if index as usize >= DTMF_MEMORY_CHANNELS {
            Err(DtmfMemoryError::ChannelOutOfRange { channel: index })
        } else {
            Ok(Self(index))
        }
    }

    /// The number.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl fmt::Display for DtmfChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "CH{}", self.0)
    }
}

/// What a channel holds: a name and a code of up to `N` characters. One of the
/// two can be empty.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DtmfEntry<const N: usize> {
    name: [u8; N],
    code: [u8; N],
}

impl<const N: usize> DtmfEntry<N> {
    /// What an unused channel has.
    const UNUSED: Self = Self {
        name: [0; N],
        code: [0; N],
    };

    /// A channel with this name and code.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::Name`] for a name that is no [`StoredText`] of
    /// `N` bytes, [`DtmfMemoryError::InvalidCode`] for a code of more than `N`
    /// characters or with another one than `0` to `9`, `A` to `D`, `*`, `#` and the
    /// space, and [`DtmfMemoryError::Empty`] when both are empty.
    pub fn new(name: &str, code: &str) -> Result<Self, DtmfMemoryError> {
        let name = *StoredText::<N>::new(name)?.as_bytes();
        let mut stored = [0; N];
        match stored.get_mut(..code.len()) {
            Some(field) if code.bytes().all(is_code_byte) => field.copy_from_slice(code.as_bytes()),
            _ => {
                return Err(DtmfMemoryError::InvalidCode {
                    code: code.to_owned(),
                    capacity: N,
                });
            }
        }
        let entry = Self { name, code: stored };
        if entry.is_unused() {
            return Err(DtmfMemoryError::Empty);
        }
        Ok(entry)
    }

    /// The channel with this stored name and code, or `None` for an unused one.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::Name`] or [`DtmfMemoryError::MalformedCode`] for
    /// a name or a code that [`Self::new`] refuses, or that has something after its
    /// first NUL.
    pub fn from_bytes(name: [u8; N], code: [u8; N]) -> Result<Option<Self>, DtmfMemoryError> {
        let entry = Self { name, code };
        Ok(entry.checked()?.copied())
    }

    /// The name, which can be empty.
    #[must_use]
    pub fn name(&self) -> StoredText<N> {
        StoredText::from_bytes(self.name).unwrap_or_default()
    }

    /// The code, which can be empty.
    #[must_use]
    pub fn code(&self) -> &str {
        stored_code(&self.code).unwrap_or_default()
    }

    /// The bytes that store the name.
    #[must_use]
    pub const fn name_bytes(&self) -> &[u8; N] {
        &self.name
    }

    /// The bytes that store the code.
    #[must_use]
    pub const fn code_bytes(&self) -> &[u8; N] {
        &self.code
    }

    fn is_unused(&self) -> bool {
        *self == Self::UNUSED
    }

    /// This channel, or `None` for an unused one, after a check of its bytes.
    fn checked(&self) -> Result<Option<&Self>, DtmfMemoryError> {
        let _name = StoredText::from_bytes(self.name)?;
        if stored_code(&self.code).is_none() {
            let bytes = self.code.to_vec();
            return Err(DtmfMemoryError::MalformedCode { bytes });
        }
        Ok((!self.is_unused()).then_some(self))
    }
}

impl DtmfMemoryEntry {
    /// A channel that asks an `EchoLink` node how a station is doing: whether it is
    /// logged on, and its node number (Query by Call).
    ///
    /// ```
    /// use kenwood_tmd750::memory::dtmf::DtmfMemoryEntry;
    ///
    /// let query = DtmfMemoryEntry::query_by_call("W1AW")?;
    /// assert_eq!(query.name().to_string(), "W1AW");
    /// assert_eq!(query.code(), "0791102191#");
    /// # Ok::<(), kenwood_tmd750::memory::dtmf::DtmfMemoryError>(())
    /// ```
    ///
    /// The name is the callsign. The code is `07`, two digits for each character,
    /// and `#`. A letter is the key that has it and its place there, with Q and Z
    /// on `1`, and a digit has `0` after it. `07` is what a node has until its
    /// owner changes the command.
    ///
    /// The code has room for six characters. Take the first six of a longer
    /// callsign: a node then looks for the first station that fits.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::InvalidCallsign`] for anything but one to six
    /// letters and digits. Leave out the end of a callsign such as `W1AW-L`.
    #[doc(alias = "EchoLink")]
    pub fn query_by_call(callsign: &str) -> Result<Self, DtmfMemoryError> {
        let callsign = callsign.to_ascii_uppercase();
        let digits: Option<String> = callsign.chars().map(echolink_digits).collect();
        match digits {
            Some(digits) if matches!(digits.len(), 2..=12) => {
                Self::new(&callsign, &format!("07{digits}#"))
            }
            _ => Err(DtmfMemoryError::InvalidCallsign { callsign }),
        }
    }
}

/// The letters on the keys 1 to 9, as `EchoLink` counts them.
const LETTERS: [&str; 9] = ["QZ", "ABC", "DEF", "GHI", "JKL", "MNO", "PRS", "TUV", "WXY"];

/// The two digits for a capital letter or a digit of a callsign.
fn echolink_digits(character: char) -> Option<String> {
    if character.is_ascii_digit() {
        return Some(format!("{character}0"));
    }
    (1..).zip(LETTERS).find_map(|(key, letters)| {
        let place = letters.find(character)? + 1;
        Some(format!("{key}{place}"))
    })
}

/// The code before the name, both in quotes: `"123456" "W1AW-L"`.
impl<const N: usize> fmt::Display for DtmfEntry<N> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?} {:?}", self.code(), self.name().to_string())
    }
}

impl<const N: usize> fmt::Debug for DtmfEntry<N> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DtmfEntry")
            .field("name", &self.name().to_string())
            .field("code", &self.code())
            .finish()
    }
}

const fn is_code_byte(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'A'..=b'D' | b'*' | b'#' | b' ')
}

/// The code in `bytes`, unless it has a character that no code has, or
/// something after its first NUL.
fn stored_code(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|&byte| byte == 0);
    let (code, filling) = bytes.split_at(end.unwrap_or(bytes.len()));
    let is_code = code.iter().copied().all(is_code_byte);
    (is_code && filling.iter().all(|&byte| byte == 0))
        .then(|| std::str::from_utf8(code).ok())
        .flatten()
}

/// The channels of both memories. The default has no used channel.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DtmfMemories {
    dtmf: [DtmfMemoryEntry; DTMF_MEMORY_CHANNELS],
    echolink: [EchoLinkMemoryEntry; DTMF_MEMORY_CHANNELS],
}

impl Default for DtmfMemories {
    fn default() -> Self {
        Self {
            dtmf: [DtmfEntry::UNUSED; DTMF_MEMORY_CHANNELS],
            echolink: [DtmfEntry::UNUSED; DTMF_MEMORY_CHANNELS],
        }
    }
}

impl DtmfMemories {
    /// Where the channels are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        DtmfMemoryKind::ALL
            .into_iter()
            .flat_map(|kind| [kind.codes(), kind.names()])
            .collect()
    }

    /// Read both memories. A channel that cannot be read is in
    /// [`Self::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, DtmfMemoryError> {
        Ok(Self {
            dtmf: read_channels(memory, DtmfMemoryKind::Dtmf)?,
            echolink: read_channels(memory, DtmfMemoryKind::EchoLink)?,
        })
    }

    /// A channel of the DTMF memory, or `None` for one that is unused or cannot be
    /// read.
    #[must_use]
    pub fn dtmf(&self, channel: DtmfChannel) -> Option<&DtmfMemoryEntry> {
        let entry = self.dtmf.get(usize::from(channel.0))?;
        entry.checked().ok().flatten()
    }

    /// A channel of the `EchoLink` memory, or `None` for one that is unused or
    /// cannot be read.
    #[must_use]
    pub fn echolink(&self, channel: DtmfChannel) -> Option<&EchoLinkMemoryEntry> {
        let entry = self.echolink.get(usize::from(channel.0))?;
        entry.checked().ok().flatten()
    }

    /// The channels that cannot be read, each as a [`DtmfMemoryError::Entry`].
    /// [`Self::store`] keeps their bytes.
    pub fn unreadable(&self) -> impl Iterator<Item = DtmfMemoryError> {
        let dtmf = faults(DtmfMemoryKind::Dtmf, &self.dtmf);
        dtmf.chain(faults(DtmfMemoryKind::EchoLink, &self.echolink))
    }

    /// Put `entry` into a channel of the DTMF memory.
    pub fn set_dtmf(&mut self, channel: DtmfChannel, entry: DtmfMemoryEntry) {
        put(&mut self.dtmf, channel, entry);
    }

    /// Put `entry` into a channel of the `EchoLink` memory.
    pub fn set_echolink(&mut self, channel: DtmfChannel, entry: EchoLinkMemoryEntry) {
        put(&mut self.echolink, channel, entry);
    }

    /// Clear a channel of one of the memories.
    pub fn clear(&mut self, kind: DtmfMemoryKind, channel: DtmfChannel) {
        match kind {
            DtmfMemoryKind::Dtmf => put(&mut self.dtmf, channel, DtmfEntry::UNUSED),
            DtmfMemoryKind::EchoLink => put(&mut self.echolink, channel, DtmfEntry::UNUSED),
        }
    }

    /// Store both memories. A channel that was not changed keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::NotRead`] when `memory` does not hold them;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), DtmfMemoryError> {
        memory.require(&Self::regions())?;
        store_channels(&self.dtmf, memory, DtmfMemoryKind::Dtmf)?;
        store_channels(&self.echolink, memory, DtmfMemoryKind::EchoLink)?;
        Ok(())
    }
}

impl fmt::Debug for DtmfMemories {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dtmf = DtmfChannel::ALL.map(|channel| self.dtmf(channel));
        let echolink = DtmfChannel::ALL.map(|channel| self.echolink(channel));
        formatter
            .debug_struct("DtmfMemories")
            .field("dtmf", &dtmf)
            .field("echolink", &echolink)
            .finish_non_exhaustive()
    }
}

/// Change what `channel` holds.
fn put<E>(channels: &mut [E], channel: DtmfChannel, entry: E) {
    if let Some(place) = channels.get_mut(usize::from(channel.0)) {
        *place = entry;
    }
}

/// The channels of one memory that cannot be read.
fn faults<const N: usize>(
    kind: DtmfMemoryKind,
    channels: &[DtmfEntry<N>; DTMF_MEMORY_CHANNELS],
) -> impl Iterator<Item = DtmfMemoryError> {
    let channels = channels.iter().zip(DtmfChannel::ALL);
    channels.filter_map(move |(entry, channel)| {
        let source = Box::new(entry.checked().err()?);
        Some(DtmfMemoryError::Entry {
            kind,
            channel,
            source,
        })
    })
}

/// The channels of one memory, unchecked.
fn read_channels<const N: usize>(
    memory: &Configuration,
    kind: DtmfMemoryKind,
) -> Result<[DtmfEntry<N>; DTMF_MEMORY_CHANNELS], NotRead> {
    let (names, _none) = memory.bytes(kind.names())?.as_chunks();
    let (codes, _none) = memory.bytes(kind.codes())?.as_chunks();
    let mut channels = [DtmfEntry::UNUSED; DTMF_MEMORY_CHANNELS];
    for (entry, (&name, &code)) in channels.iter_mut().zip(names.iter().zip(codes)) {
        *entry = DtmfEntry { name, code };
    }
    Ok(channels)
}

/// Store the channels of one memory.
fn store_channels<const N: usize>(
    channels: &[DtmfEntry<N>; DTMF_MEMORY_CHANNELS],
    memory: &mut Configuration,
    kind: DtmfMemoryKind,
) -> Result<(), NotRead> {
    let (names, _none) = memory.bytes_mut(kind.names())?.as_chunks_mut();
    for (stored, entry) in names.iter_mut().zip(channels) {
        *stored = entry.name;
    }
    let (codes, _none) = memory.bytes_mut(kind.codes())?.as_chunks_mut();
    for (stored, entry) in codes.iter_mut().zip(channels) {
        *stored = entry.code;
    }
    Ok(())
}

/// Why the channels cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DtmfMemoryError {
    /// The memories were not read from the radio.
    #[error("the DTMF and EchoLink memories were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A name cannot be stored, or a stored name is no text.
    #[error(transparent)]
    Name(#[from] StoredTextError),
    /// A code is too long, or has another character than `0` to `9`, `A` to
    /// `D`, `*`, `#` and the space.
    #[error(
        "code {code:?} is longer than {capacity} characters or holds one other than 0-9, A-D, *, # and space"
    )]
    InvalidCode {
        /// The code.
        code: String,
        /// How many characters it can have.
        capacity: usize,
    },
    /// A callsign for [`DtmfMemoryEntry::query_by_call`] is too long, empty, or has
    /// another character than a letter or a digit.
    #[error("{callsign:?} is no callsign of one to six letters and digits")]
    InvalidCallsign {
        /// The callsign, in capitals.
        callsign: String,
    },
    /// A channel has neither a name nor a code. [`DtmfMemories::clear`] empties
    /// a channel.
    #[error("a DTMF or EchoLink memory channel needs a name or a code")]
    Empty,
    /// A stored code has a character that no code has, or something after its first
    /// NUL.
    #[error("the bytes {bytes:02X?} are no code")]
    MalformedCode {
        /// Its bytes.
        bytes: Vec<u8>,
    },
    /// The channels are `CH0` to `CH9`.
    #[error("channel {channel} is outside CH0 to CH9")]
    ChannelOutOfRange {
        /// The number that was asked for.
        channel: u8,
    },
    /// A stored channel cannot be read.
    #[error("{kind} {channel}: {source}")]
    Entry {
        /// The memory.
        kind: DtmfMemoryKind,
        /// The channel.
        channel: DtmfChannel,
        /// What is wrong with it.
        source: Box<Self>,
    },
}
