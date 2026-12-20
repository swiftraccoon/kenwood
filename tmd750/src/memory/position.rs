//! The GPS position memory: up to a hundred places, each with a name, a time,
//! a latitude and longitude, an altitude and an APRS symbol.
//!
//! A standard backup does not hold it; it is one of the
//! [extras](crate::radio::backup::BackupExtra) that a backup can take. How the
//! radio shows a position that a program stored is unverified.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::StoredText;
//! use kenwood_tmd750::memory::position::PositionMemory;
//!
//! fn rename_the_first(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut positions = PositionMemory::read(memory)?;
//!     if let Some(first) = positions.get_mut(0) {
//!         first.name = StoredText::new("HOME")?;
//!     }
//!     positions.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x4C000` | 100 × 32 | 100 slots |
//! | `0x4CC80` | 128 | no known meaning, kept |
//! | `0x4CF00` | 100 | the slots of the positions, in the order of the list; `0xFF` for none |
//! | `0x4CF64` | 156 | no known meaning, kept |
//!
//! A slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 9 | name, a [`StoredText`] |
//! | 9 | 6 | time in UTC: years since 2000, month, day, hour, minute, second |
//! | 15 | 1 | bits 0 and 1: whether the GPS receiver had a position; bit 2: south; bit 3: west; bits 4 to 7: unknown |
//! | 16 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes) |
//! | 20 | 4 | longitude in the same form |
//! | 24 | 4 | altitude in meters, signed |
//! | 28 | 2 | APRS symbol: table, code |
//! | 30 | 2 | unknown |
//!
//! Numbers are little-endian. An empty slot has nine NUL bytes and then `0xFF`.
//! The official program stores the first position in slot 0, the second in slot
//! 1 and so on, and so does [`PositionMemory::store`].

use std::fmt;

use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::error::ValidationError;
use crate::protocol::mcp::regions::POSITION_MEMORY;
use crate::types::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, Region,
};

#[cfg(test)]
#[path = "position_tests.rs"]
mod tests;

/// The positions that the memory has room for.
pub const POSITION_MEMORY_ENTRIES: usize = 100;
/// The bytes of a stored position.
pub const POSITION_RECORD_SIZE: usize = 32;
/// The bytes of the name of a position.
pub const POSITION_NAME_SIZE: usize = 9;

const SLOTS: Region = Region::const_new(0x4_C000, 0x4_CC80);
/// The slots in the order of the list.
const ORDER: Region = Region::const_new(0x4_CF00, 0x4_CF64);
/// Stands for no slot in [`ORDER`], and for an empty slot in the year.
const NONE: u8 = 0xFF;
/// What the official program puts in the unknown bits of byte 15.
const PROGRAM_FLAG_BITS: u8 = 0xF;
const EMPTY_SLOT: [u8; POSITION_RECORD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// A time in UTC, in the years 2000 to 2099.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionTime {
    year: u8,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl PositionTime {
    /// This second of this day.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::InvalidTime`] for another year than 2000
    /// to 2099, and for a day or a time of day that does not exist.
    pub fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<Self, PositionMemoryError> {
        let invalid = || PositionMemoryError::InvalidTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        let since_2000 = year
            .checked_sub(2000)
            .and_then(|years| u8::try_from(years).ok())
            .filter(|years| *years <= 99)
            .ok_or_else(invalid)?;
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if year.is_multiple_of(4) => 29,
            2 => 28,
            _ => return Err(invalid()),
        };
        if day == 0 || day > days || hour > 23 || minute > 59 || second > 59 {
            return Err(invalid());
        }
        Ok(Self {
            year: since_2000,
            month,
            day,
            hour,
            minute,
            second,
        })
    }

    /// The year, 2000 to 2099.
    #[must_use]
    pub fn year(self) -> u16 {
        2000 + u16::from(self.year)
    }

    /// The month, 1 to 12.
    #[must_use]
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month.
    #[must_use]
    pub const fn day(self) -> u8 {
        self.day
    }

    /// The hour, 0 to 23.
    #[must_use]
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, 0 to 59.
    #[must_use]
    pub const fn minute(self) -> u8 {
        self.minute
    }

    /// The second, 0 to 59.
    #[must_use]
    pub const fn second(self) -> u8 {
        self.second
    }

    fn from_stored(stored: [u8; 6]) -> Result<Self, PositionMemoryError> {
        let [year, month, day, hour, minute, second] = stored;
        Self::new(2000 + u16::from(year), month, day, hour, minute, second)
    }

    const fn to_stored(self) -> [u8; 6] {
        [
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
        ]
    }
}

impl fmt::Display for PositionTime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            self.year(),
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second
        )
    }
}

/// An APRS symbol: the character of its table and that of the symbol in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionSymbol {
    table: u8,
    code: u8,
}

impl PositionSymbol {
    /// `\K`, which the official program gives to a new position.
    pub const PROGRAM_DEFAULT: Self = Self {
        table: b'\\',
        code: b'K',
    };

    /// The symbol with these two characters.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::InvalidSymbol`] unless both are among
    /// `!` to `~`.
    pub const fn new(table: u8, code: u8) -> Result<Self, PositionMemoryError> {
        if table.is_ascii_graphic() && code.is_ascii_graphic() {
            Ok(Self { table, code })
        } else {
            Err(PositionMemoryError::InvalidSymbol { table, code })
        }
    }

    /// The character of the table.
    #[must_use]
    pub const fn table(self) -> u8 {
        self.table
    }

    /// The character of the symbol in its table.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.code
    }
}

impl fmt::Display for PositionSymbol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}{}",
            char::from(self.table),
            char::from(self.code)
        )
    }
}

packed_byte!(
    /// Whether the GPS receiver had a position (`0..=3`). The official program
    /// stores 0 for a position that was typed in.
    GpsFixBits, 3
);
packed_byte!(
    /// The unknown bits beside it (`0..=15`).
    PositionFlagBits, 15
);

/// A position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPosition {
    /// The name.
    pub name: StoredText<POSITION_NAME_SIZE>,
    /// When the position was stored.
    pub time: PositionTime,
    /// Whether the GPS receiver had a position.
    pub gps_fix: GpsFixBits,
    /// Bits 4 to 7 of byte 15, whose meaning is unknown.
    pub flag_bits: PositionFlagBits,
    /// The latitude.
    pub latitude: Latitude,
    /// The longitude.
    pub longitude: Longitude,
    /// The altitude in meters. The official program takes -500 to 15,000.
    pub altitude: i32,
    /// The APRS symbol.
    pub symbol: PositionSymbol,
    /// Bytes 30 and 31, whose meaning is unknown.
    pub reserved: [u8; 2],
}

impl StoredPosition {
    /// A position with what the official program puts in the other fields when
    /// somebody types a position in.
    #[must_use]
    pub const fn new(
        name: StoredText<POSITION_NAME_SIZE>,
        time: PositionTime,
        latitude: Latitude,
        longitude: Longitude,
        altitude: i32,
        symbol: PositionSymbol,
    ) -> Self {
        Self {
            name,
            time,
            gps_fix: GpsFixBits::ZERO,
            flag_bits: PositionFlagBits(PROGRAM_FLAG_BITS),
            latitude,
            longitude,
            altitude,
            symbol,
            reserved: [NONE; 2],
        }
    }

    /// The position that these bytes store.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Name`],
    /// [`PositionMemoryError::InvalidTime`],
    /// [`PositionMemoryError::Coordinate`] or
    /// [`PositionMemoryError::InvalidSymbol`] for the first field that has no
    /// valid value.
    pub fn from_bytes(bytes: [u8; POSITION_RECORD_SIZE]) -> Result<Self, PositionMemoryError> {
        let [flags] = field(&bytes, 15);
        let [table, code] = field(&bytes, 28);
        let latitude = Latitude::from_stored(flags & 0x04 != 0, field(&bytes, 16));
        let longitude = Longitude::from_stored(flags & 0x08 != 0, field(&bytes, 20));
        Ok(Self {
            name: StoredText::from_bytes(field(&bytes, 0))?,
            time: PositionTime::from_stored(field(&bytes, 9))?,
            gps_fix: GpsFixBits(flags & 0x03),
            flag_bits: PositionFlagBits(flags >> 4),
            latitude: Latitude::new(latitude.hemisphere(), validated(latitude.coordinate())?)?,
            longitude: Longitude::new(longitude.hemisphere(), validated(longitude.coordinate())?)?,
            altitude: i32::from_le_bytes(field(&bytes, 24)),
            symbol: PositionSymbol::new(table, code)?,
            reserved: field(&bytes, 30),
        })
    }

    /// The bytes that store it.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; POSITION_RECORD_SIZE] {
        let mut bytes = [0; POSITION_RECORD_SIZE];
        let mut flags = (self.flag_bits.get() << 4) | self.gps_fix.get();
        if self.latitude.hemisphere() == LatitudeHemisphere::South {
            flags |= 0x04;
        }
        if self.longitude.hemisphere() == LongitudeHemisphere::West {
            flags |= 0x08;
        }
        let runs: [(usize, &[u8]); 8] = [
            (0, self.name.as_bytes()),
            (9, &self.time.to_stored()),
            (15, &[flags]),
            (16, &self.latitude.coordinate().to_stored()),
            (20, &self.longitude.coordinate().to_stored()),
            (24, &self.altitude.to_le_bytes()),
            (28, &[self.symbol.table, self.symbol.code]),
            (30, &self.reserved),
        ];
        for (start, run) in runs {
            if let Some(target) = bytes.get_mut(start..start + run.len()) {
                target.copy_from_slice(run);
            }
        }
        bytes
    }
}

/// The `N` bytes of `record` from `start` on.
fn field<const N: usize>(record: &[u8; POSITION_RECORD_SIZE], start: usize) -> [u8; N] {
    let mut field = [0; N];
    for (destination, source) in field.iter_mut().zip(record.iter().skip(start)) {
        *destination = *source;
    }
    field
}

/// The same angle, if there is one with these numbers.
const fn validated(coordinate: Coordinate) -> Result<Coordinate, ValidationError> {
    Coordinate::new(
        coordinate.degrees(),
        coordinate.minutes(),
        coordinate.ten_thousandths(),
    )
}

/// The positions in the order of the list. The default is an empty list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PositionMemory {
    entries: Vec<StoredPosition>,
}

impl PositionMemory {
    /// Where the positions are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        POSITION_MEMORY.to_vec()
    }

    /// Read the positions.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NotRead`] when they were not read,
    /// [`PositionMemoryError::SlotOutOfRange`],
    /// [`PositionMemoryError::DuplicateSlot`] or
    /// [`PositionMemoryError::EmptySlotListed`] when the stored order names a
    /// slot that does not exist, that it named before or that is empty, and the
    /// errors of [`StoredPosition::from_bytes`].
    pub fn read(memory: &Configuration) -> Result<Self, PositionMemoryError> {
        let (slots, _none) = memory.bytes(SLOTS)?.as_chunks();
        let mut seen = [false; POSITION_MEMORY_ENTRIES];
        let mut entries = Vec::new();
        for &slot in memory.bytes(ORDER)? {
            if slot == NONE {
                continue;
            }
            let place = usize::from(slot);
            let (record, seen) = slots
                .get(place)
                .zip(seen.get_mut(place))
                .ok_or(PositionMemoryError::SlotOutOfRange { slot })?;
            if std::mem::replace(seen, true) {
                return Err(PositionMemoryError::DuplicateSlot { slot });
            }
            if record.get(9) == Some(&NONE) {
                return Err(PositionMemoryError::EmptySlotListed { slot });
            }
            entries.push(StoredPosition::from_bytes(*record)?);
        }
        Ok(Self { entries })
    }

    /// A list of these positions in this order.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Full`] for more than
    /// [`POSITION_MEMORY_ENTRIES`].
    pub fn from_entries(entries: Vec<StoredPosition>) -> Result<Self, PositionMemoryError> {
        if entries.len() > POSITION_MEMORY_ENTRIES {
            return Err(PositionMemoryError::Full);
        }
        Ok(Self { entries })
    }

    /// How many positions there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The positions in the order of the list.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = &StoredPosition> + ExactSizeIterator + Clone {
        self.entries.iter()
    }

    /// The position with this number, counted from 0.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&StoredPosition> {
        self.entries.get(index)
    }

    /// The position with this number, counted from 0, to change it.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut StoredPosition> {
        self.entries.get_mut(index)
    }

    /// Add a position at the end of the list.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Full`] for a full list, which stays as it
    /// was.
    pub fn push(&mut self, entry: StoredPosition) -> Result<(), PositionMemoryError> {
        self.insert(self.len(), entry)
    }

    /// Add a position in front of the one with this number, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Full`] for a full list and
    /// [`PositionMemoryError::NoEntry`] for a number past the end. The list then
    /// stays as it was.
    pub fn insert(
        &mut self,
        index: usize,
        entry: StoredPosition,
    ) -> Result<(), PositionMemoryError> {
        if self.len() >= POSITION_MEMORY_ENTRIES {
            return Err(PositionMemoryError::Full);
        }
        if index > self.len() {
            return Err(PositionMemoryError::NoEntry { index });
        }
        self.entries.insert(index, entry);
        Ok(())
    }

    /// Take out the position with this number, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NoEntry`] past the last position.
    pub fn remove(&mut self, index: usize) -> Result<StoredPosition, PositionMemoryError> {
        if index >= self.len() {
            return Err(PositionMemoryError::NoEntry { index });
        }
        Ok(self.entries.remove(index))
    }

    /// Store the positions in place of those that `memory` holds.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NotRead`] when `memory` does not hold
    /// them; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), PositionMemoryError> {
        memory.require(&[SLOTS, ORDER])?;
        let mut entries = self.entries.iter();
        let (slots, _none) = memory.bytes_mut(SLOTS)?.as_chunks_mut();
        for slot in slots {
            *slot = entries.next().map_or(EMPTY_SLOT, StoredPosition::to_bytes);
        }
        for (place, slot) in memory.bytes_mut(ORDER)?.iter_mut().zip(0_u8..) {
            *place = if usize::from(slot) < self.len() {
                slot
            } else {
                NONE
            };
        }
        Ok(())
    }
}

/// Why the positions cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PositionMemoryError {
    /// The positions were not read from the radio.
    #[error("the position memory was not read: {0}")]
    NotRead(#[from] NotRead),
    /// The memory has room for [`POSITION_MEMORY_ENTRIES`] positions.
    #[error("the position memory holds at most {POSITION_MEMORY_ENTRIES} positions")]
    Full,
    /// The list has no position with this number.
    #[error("there is no position {index}")]
    NoEntry {
        /// The number that was asked for, counted from 0.
        index: usize,
    },
    /// The stored order names a slot that does not exist.
    #[error("the position index lists slot {slot}, outside the {POSITION_MEMORY_ENTRIES} slots")]
    SlotOutOfRange {
        /// The slot.
        slot: u8,
    },
    /// The stored order names a slot twice.
    #[error("position slot {slot} is listed twice in the index")]
    DuplicateSlot {
        /// The slot.
        slot: u8,
    },
    /// The stored order names an empty slot.
    #[error("position slot {slot} is empty but listed in the index")]
    EmptySlotListed {
        /// The slot.
        slot: u8,
    },
    /// There is no such time, or it is not in the years 2000 to 2099.
    #[error(
        "{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} is not a valid position time"
    )]
    InvalidTime {
        /// The year.
        year: u16,
        /// The month.
        month: u8,
        /// The day.
        day: u8,
        /// The hour.
        hour: u8,
        /// The minute.
        minute: u8,
        /// The second.
        second: u8,
    },
    /// One of the characters of a symbol is not among `!` to `~`.
    #[error("symbol bytes {table:#04X} {code:#04X} are not graphic ASCII")]
    InvalidSymbol {
        /// The character of the table.
        table: u8,
        /// The character of the symbol.
        code: u8,
    },
    /// A name has no stored form, or its bytes are none.
    #[error(transparent)]
    Name(#[from] StoredTextError),
    /// A latitude or longitude is no place on the earth.
    #[error(transparent)]
    Coordinate(#[from] ValidationError),
}
