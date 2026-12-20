//! The channels of the automatic dialer: the DTMF memory (Menu 163) and the
//! `EchoLink` memory (Menu 164).
//!
//! Each has ten channels with a name and a code, which the radio sends as DTMF
//! tones. What it does with a channel that has a name and no code is unknown.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::dtmf::{DtmfChannel, DtmfMemories, EchoLinkMemoryEntry};
//!
//! fn store_a_node(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut memories = DtmfMemories::read(memory)?;
//!     let node = EchoLinkMemoryEntry::new("W1AW-L", "123456")?;
//!     memories.set_echolink(DtmfChannel::new(1)?, node);
//!     memories.store(memory)?;
//!     Ok(())
//! }
//! ```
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
//! Names and codes are ASCII, filled with NUL. A code has the characters `0` to
//! `9`, `A` to `D`, `*` and `#`, and a space for a pause. A channel without a
//! name and a code is unused.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{Configuration, NotRead};
use crate::types::Region;

#[cfg(test)]
#[path = "dtmf_tests.rs"]
mod tests;

/// The channels of each memory.
pub const DTMF_MEMORY_CHANNELS: usize = 10;
/// The characters that a name or a code of the DTMF memory can have.
pub const DTMF_FIELD_SIZE: usize = 16;
/// The characters that a name or a code of the `EchoLink` memory can have.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DtmfEntry<const N: usize> {
    name: [u8; N],
    code: [u8; N],
}

impl<const N: usize> DtmfEntry<N> {
    /// A channel with this name and code.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::InvalidName`] for a name of more than `N`
    /// characters or with one that is not printable ASCII,
    /// [`DtmfMemoryError::InvalidCode`] for a code of more than `N` characters
    /// or with another one than `0` to `9`, `A` to `D`, `*`, `#` and the space,
    /// and [`DtmfMemoryError::Empty`] when both are empty.
    pub fn new(name: &str, code: &str) -> Result<Self, DtmfMemoryError> {
        let name_field = field(name, is_name_byte).ok_or_else(|| DtmfMemoryError::InvalidName {
            name: name.to_owned(),
            capacity: N,
        })?;
        let code_field = field(code, is_code_byte).ok_or_else(|| DtmfMemoryError::InvalidCode {
            code: code.to_owned(),
            capacity: N,
        })?;
        if name.is_empty() && code.is_empty() {
            return Err(DtmfMemoryError::Empty);
        }
        Ok(Self {
            name: name_field,
            code: code_field,
        })
    }

    /// The channel with this stored name and code, or `None` for an unused one.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::Malformed`] for a name or code that
    /// [`Self::new`] refuses, or with something after its first NUL.
    pub fn from_bytes(name: [u8; N], code: [u8; N]) -> Result<Option<Self>, DtmfMemoryError> {
        let malformed = |bytes: &[u8; N]| DtmfMemoryError::Malformed {
            bytes: bytes.to_vec(),
        };
        if text(&name, is_name_byte).is_none() {
            return Err(malformed(&name));
        }
        if text(&code, is_code_byte).is_none() {
            return Err(malformed(&code));
        }
        let unused = name.iter().chain(&code).all(|&byte| byte == 0);
        Ok((!unused).then_some(Self { name, code }))
    }

    /// The name, which can be empty.
    #[must_use]
    pub fn name(&self) -> &str {
        text(&self.name, is_name_byte).unwrap_or_default()
    }

    /// The code, which can be empty.
    #[must_use]
    pub fn code(&self) -> &str {
        text(&self.code, is_code_byte).unwrap_or_default()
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
}

impl<const N: usize> fmt::Display for DtmfEntry<N> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?} {:?}", self.code(), self.name())
    }
}

const fn is_name_byte(byte: u8) -> bool {
    matches!(byte, b' '..=b'~')
}

const fn is_code_byte(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'A'..=b'D' | b'*' | b'#' | b' ')
}

/// The bytes that store `value`, unless it is longer than `N` bytes or has a
/// byte that is not allowed.
fn field<const N: usize>(value: &str, is_allowed: fn(u8) -> bool) -> Option<[u8; N]> {
    if value.len() > N || !value.bytes().all(is_allowed) {
        return None;
    }
    let mut stored = [0; N];
    for (destination, source) in stored.iter_mut().zip(value.bytes()) {
        *destination = source;
    }
    Some(stored)
}

/// The stored text, unless it has a byte that is not allowed, or something
/// after its first NUL.
fn text(bytes: &[u8], is_allowed: fn(u8) -> bool) -> Option<&str> {
    let length = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    let (value, padding) = bytes.split_at(length);
    if value.iter().copied().all(is_allowed) && padding.iter().all(|&byte| byte == 0) {
        std::str::from_utf8(value).ok()
    } else {
        None
    }
}

/// The channels of both memories. The default has no used channel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DtmfMemories {
    dtmf: [Option<DtmfMemoryEntry>; DTMF_MEMORY_CHANNELS],
    echolink: [Option<EchoLinkMemoryEntry>; DTMF_MEMORY_CHANNELS],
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

    /// Read both memories.
    ///
    /// # Errors
    ///
    /// Returns [`DtmfMemoryError::NotRead`] when they were not read, and
    /// [`DtmfMemoryError::Entry`] for a channel that [`DtmfEntry::from_bytes`]
    /// refuses.
    pub fn read(memory: &Configuration) -> Result<Self, DtmfMemoryError> {
        Ok(Self {
            dtmf: read_channels(memory, DtmfMemoryKind::Dtmf)?,
            echolink: read_channels(memory, DtmfMemoryKind::EchoLink)?,
        })
    }

    /// A channel of the DTMF memory, or `None` for an unused one.
    #[must_use]
    pub fn dtmf(&self, channel: DtmfChannel) -> Option<&DtmfMemoryEntry> {
        self.dtmf.get(usize::from(channel.0))?.as_ref()
    }

    /// A channel of the `EchoLink` memory, or `None` for an unused one.
    #[must_use]
    pub fn echolink(&self, channel: DtmfChannel) -> Option<&EchoLinkMemoryEntry> {
        self.echolink.get(usize::from(channel.0))?.as_ref()
    }

    /// Put `entry` into a channel of the DTMF memory.
    pub fn set_dtmf(&mut self, channel: DtmfChannel, entry: DtmfMemoryEntry) {
        put(&mut self.dtmf, channel, Some(entry));
    }

    /// Put `entry` into a channel of the `EchoLink` memory.
    pub fn set_echolink(&mut self, channel: DtmfChannel, entry: EchoLinkMemoryEntry) {
        put(&mut self.echolink, channel, Some(entry));
    }

    /// Clear a channel of one of the memories.
    pub fn clear(&mut self, kind: DtmfMemoryKind, channel: DtmfChannel) {
        match kind {
            DtmfMemoryKind::Dtmf => put(&mut self.dtmf, channel, None),
            DtmfMemoryKind::EchoLink => put(&mut self.echolink, channel, None),
        }
    }

    /// Store both memories in place of those that `memory` holds.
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

/// Change what `channel` holds.
fn put<E>(channels: &mut [Option<E>], channel: DtmfChannel, entry: Option<E>) {
    if let Some(place) = channels.get_mut(usize::from(channel.0)) {
        *place = entry;
    }
}

/// The channels of one memory.
fn read_channels<const N: usize>(
    memory: &Configuration,
    kind: DtmfMemoryKind,
) -> Result<[Option<DtmfEntry<N>>; DTMF_MEMORY_CHANNELS], DtmfMemoryError> {
    let (names, _none) = memory.bytes(kind.names())?.as_chunks();
    let (codes, _none) = memory.bytes(kind.codes())?.as_chunks();
    let mut channels = [None; DTMF_MEMORY_CHANNELS];
    let stored = names.iter().zip(codes).zip(DtmfChannel::ALL);
    for (entry, ((name, code), channel)) in channels.iter_mut().zip(stored) {
        *entry = DtmfEntry::from_bytes(*name, *code).map_err(|source| DtmfMemoryError::Entry {
            kind,
            channel,
            source: Box::new(source),
        })?;
    }
    Ok(channels)
}

/// Store the channels of one memory.
fn store_channels<const N: usize>(
    channels: &[Option<DtmfEntry<N>>; DTMF_MEMORY_CHANNELS],
    memory: &mut Configuration,
    kind: DtmfMemoryKind,
) -> Result<(), NotRead> {
    let (names, _none) = memory.bytes_mut(kind.names())?.as_chunks_mut();
    for (stored, entry) in names.iter_mut().zip(channels) {
        *stored = entry.map_or([0; N], |entry| entry.name);
    }
    let (codes, _none) = memory.bytes_mut(kind.codes())?.as_chunks_mut();
    for (stored, entry) in codes.iter_mut().zip(channels) {
        *stored = entry.map_or([0; N], |entry| entry.code);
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
    /// A name is too long, or has a character that is not printable ASCII.
    #[error(
        "name {name:?} is longer than {capacity} bytes or holds a character outside printable ASCII"
    )]
    InvalidName {
        /// The name.
        name: String,
        /// How many characters it can have.
        capacity: usize,
    },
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
    /// A channel has neither a name nor a code. [`DtmfMemories::clear`] empties
    /// a channel.
    #[error("a DTMF or EchoLink memory channel needs a name or a code")]
    Empty,
    /// A stored name or code has a character that is not allowed, or something
    /// after its first NUL.
    #[error("stored field {bytes:02X?} is not zero-filled text of its character set")]
    Malformed {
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
