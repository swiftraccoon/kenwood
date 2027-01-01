//! The stored positions of the radio: up to a hundred places with the numbers 1
//! to 100, and the one that the navigation leads to, its target point.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::position::{PositionMemory, StoredPosition};
//! use kenwood_tmd750::types::Place;
//!
//! fn lead_home(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut positions = PositionMemory::read(memory)?;
//!     let place = Place::from_degrees(41.7147, -72.7272)?;
//!     let home = positions.add(StoredPosition::new("HOME".parse()?, place))?;
//!     positions.set_target(memory.active_profile()?, Some(home))?;
//!     positions.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! A standard backup holds the target points, but not the positions.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x4C000` | 100 × 32 | 100 slots |
//! | `0x4CC80` | 128 | no known meaning, kept |
//! | `0x4CF00` | 100 | the slot of each number; `0xFF` for none |
//! | `0x4CF64` | 156 | no known meaning, kept |
//! | `0x50001` | 1 | the slot of the target point; `0xFF` for none. This is the one of PM Off; that of another profile is [`Profile::offset`] higher |
//!
//! A slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 9 | name, a [`StoredText`] |
//! | 9 | 6 | time in UTC: year since 2000, month, day, hour, minute, second; zeros if the clock was not set |
//! | 15 | 1 | bits 0 and 1: whether the GPS receiver had a position; bit 2: south; bit 3: west; bits 4 to 7: unknown |
//! | 16 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes); `0xFF` for none |
//! | 20 | 4 | longitude in the same form |
//! | 24 | 4 | altitude in meters, signed; 1,000,001 for none |
//! | 28 | 2 | APRS symbol: table, code; two spaces or two `0xFF` for none |
//! | 30 | 2 | unknown |
//!
//! Numbers are little-endian. A slot that was never used has nine NUL bytes and
//! then `0xFF`. When the radio sorts or clears positions, it changes only the
//! slot numbers: the position stays in its slot until another one takes that
//! slot.

use std::collections::BTreeMap;
use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use super::record::{clock, clock_bytes, field, put};
use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::error::ValidationError;
use crate::protocol::mcp::regions::POSITION_MEMORY;
use crate::types::{
    Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, Place, Profile, RealTimeClock,
    Region,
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
/// The slot of each number.
const ORDER: Region = Region::const_new(0x4_CF00, 0x4_CF64);
/// Stands for no slot in [`ORDER`] and in a target point.
const NONE: u8 = 0xFF;

const NAME: usize = 0;
const TIME: usize = 9;
const FLAGS: usize = 15;
const SOUTH: u8 = 0x04;
const WEST: u8 = 0x08;
const LATITUDE: usize = 16;
const LONGITUDE: usize = 20;
const ALTITUDE: usize = 24;
const SYMBOL: usize = 28;
const NO_ALTITUDE: i32 = 1_000_001;

/// The number of a stored position, 1 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PositionNumber(u8);

checked_integer_traits!(PositionNumber, u8, get, PositionMemoryError);
forward_formats!(PositionNumber, get: Display);

impl PositionNumber {
    /// The position with this number.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NumberOutOfRange`] for 0 and above 100.
    pub const fn new(number: u8) -> Result<Self, PositionMemoryError> {
        if matches!(number, 1..=100) {
            Ok(Self(number))
        } else {
            Err(PositionMemoryError::NumberOutOfRange { number })
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// All of them, in order.
    pub fn all() -> impl Iterator<Item = Self> + Clone {
        (1..=100).map(Self)
    }

    /// Where the number is in [`ORDER`].
    fn row(self) -> usize {
        usize::from(self.0) - 1
    }
}

/// An APRS symbol: the character of its table and that of the symbol in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionSymbol {
    table: u8,
    code: u8,
}

impl PositionSymbol {
    /// `\K`, which the radio and the official program give to a new position.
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

/// A stored position.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StoredPosition {
    bytes: [u8; POSITION_RECORD_SIZE],
}

impl StoredPosition {
    /// What a slot has that was never used.
    const UNUSED: Self = Self {
        bytes: *b"\0\0\0\0\0\0\0\0\0\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
    };

    /// A position with the symbol `\K` and neither a time nor an altitude.
    #[must_use]
    pub fn new(name: StoredText<POSITION_NAME_SIZE>, place: Place) -> Self {
        let mut position = Self::UNUSED;
        // As the official program does for a position that somebody typed in.
        put(&mut position.bytes, FLAGS, &[0xF0]);
        position.set_name(name);
        position.set_place(place);
        position.put_altitude(NO_ALTITUDE);
        position.set_time_utc(None);
        position.set_symbol(PositionSymbol::PROGRAM_DEFAULT);
        position
    }

    /// The position that these bytes store.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::EmptySlot`] for a slot that was never used.
    /// The first field without a valid value gives [`PositionMemoryError::Name`],
    /// [`PositionMemoryError::Field`] for the time or the place, or
    /// [`PositionMemoryError::InvalidSymbol`].
    pub fn from_bytes(bytes: [u8; POSITION_RECORD_SIZE]) -> Result<Self, PositionMemoryError> {
        let position = Self { bytes };
        position.check()?;
        Ok(position)
    }

    /// The bytes that store it.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; POSITION_RECORD_SIZE] {
        self.bytes
    }

    /// The name, which can be empty.
    #[must_use]
    pub fn name(&self) -> StoredText<POSITION_NAME_SIZE> {
        self.stored_name().unwrap_or_default()
    }

    /// Change the name.
    pub fn set_name(&mut self, name: StoredText<POSITION_NAME_SIZE>) {
        put(&mut self.bytes, NAME, name.as_bytes());
    }

    /// Where it is, or `None` for a position that the radio took over from a
    /// station that sent none.
    #[must_use]
    pub fn place(&self) -> Option<Place> {
        self.stored_place().ok().flatten()
    }

    /// Change where it is.
    pub fn set_place(&mut self, place: Place) {
        let (latitude, longitude) = (place.latitude, place.longitude);
        let [mut flags] = self.field(FLAGS);
        flags &= !(SOUTH | WEST);
        if latitude.hemisphere() == LatitudeHemisphere::South {
            flags |= SOUTH;
        }
        if longitude.hemisphere() == LongitudeHemisphere::West {
            flags |= WEST;
        }
        put(&mut self.bytes, FLAGS, &[flags]);
        put(
            &mut self.bytes,
            LATITUDE,
            &latitude.coordinate().to_stored(),
        );
        put(
            &mut self.bytes,
            LONGITUDE,
            &longitude.coordinate().to_stored(),
        );
    }

    /// The altitude in meters.
    #[must_use]
    pub fn altitude_meters(&self) -> Option<i32> {
        let altitude = i32::from_le_bytes(self.field(ALTITUDE));
        (altitude < NO_ALTITUDE).then_some(altitude)
    }

    /// Change the altitude.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::AltitudeOutOfRange`] below -500 and above
    /// 15,000 meters, the limits of the official program.
    pub fn set_altitude_meters(
        &mut self,
        altitude: Option<i32>,
    ) -> Result<(), PositionMemoryError> {
        let meters = altitude.unwrap_or(NO_ALTITUDE);
        if altitude.is_some() && !(-500..=15_000).contains(&meters) {
            return Err(PositionMemoryError::AltitudeOutOfRange { meters });
        }
        self.put_altitude(meters);
        Ok(())
    }

    /// When it was stored, in UTC, or `None` if the clock of the radio was not set.
    #[must_use]
    pub fn time_utc(&self) -> Option<RealTimeClock> {
        self.stored_time().ok().flatten()
    }

    /// Change the time.
    pub fn set_time_utc(&mut self, time: Option<RealTimeClock>) {
        put(&mut self.bytes, TIME, &time.map_or([0; 6], clock_bytes));
    }

    /// The APRS symbol, or `None` for a position that the radio took over from a
    /// station that sent none.
    #[must_use]
    pub fn symbol(&self) -> Option<PositionSymbol> {
        self.stored_symbol().ok().flatten()
    }

    /// Change the symbol.
    pub fn set_symbol(&mut self, symbol: PositionSymbol) {
        put(&mut self.bytes, SYMBOL, &[symbol.table, symbol.code]);
    }

    /// Fail for a slot that was never used, and for the first field that has no
    /// valid value.
    fn check(&self) -> Result<(), PositionMemoryError> {
        if *self == Self::UNUSED {
            return Err(PositionMemoryError::EmptySlot);
        }
        let _name = self.stored_name()?;
        let _time = self.stored_time()?;
        let _place = self.stored_place()?;
        let _symbol = self.stored_symbol()?;
        Ok(())
    }

    fn stored_name(&self) -> Result<StoredText<POSITION_NAME_SIZE>, StoredTextError> {
        StoredText::from_bytes(self.field(NAME))
    }

    fn stored_time(&self) -> Result<Option<RealTimeClock>, ValidationError> {
        match self.field(TIME) {
            [0, 0, 0, 0, 0, 0] => Ok(None),
            time => clock(time).map(Some),
        }
    }

    fn stored_place(&self) -> Result<Option<Place>, ValidationError> {
        let [flags] = self.field(FLAGS);
        let (latitude, longitude) = (self.field(LATITUDE), self.field(LONGITUDE));
        if [latitude, longitude] == [[0xFF; 4]; 2] {
            return Ok(None);
        }
        Ok(Some(Place {
            latitude: Latitude::try_from_stored(flags & SOUTH != 0, latitude)?,
            longitude: Longitude::try_from_stored(flags & WEST != 0, longitude)?,
        }))
    }

    fn stored_symbol(&self) -> Result<Option<PositionSymbol>, PositionMemoryError> {
        match self.field(SYMBOL) {
            [b' ', b' '] | [0xFF, 0xFF] => Ok(None),
            [table, code] => PositionSymbol::new(table, code).map(Some),
        }
    }

    fn put_altitude(&mut self, meters: i32) {
        put(&mut self.bytes, ALTITUDE, &meters.to_le_bytes());
    }

    fn field<const N: usize>(&self, start: usize) -> [u8; N] {
        field(&self.bytes, start)
    }
}

impl fmt::Debug for StoredPosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredPosition")
            .field("name", &self.name().to_string())
            .field("place", &self.place())
            .field("altitude_meters", &self.altitude_meters())
            .field("time_utc", &self.time_utc())
            .field("symbol", &self.symbol())
            .finish_non_exhaustive()
    }
}

/// The stored positions, and the target point of each profile.
///
/// A number has a position, has none, or has one that cannot be read. The
/// default has no position and no target point.
#[derive(Clone, PartialEq, Eq, Hash)]
#[doc(alias = "Mark Function")]
pub struct PositionMemory {
    /// The slot of each number.
    order: [u8; POSITION_MEMORY_ENTRIES],
    slots: Vec<StoredPosition>,
    /// The slot of the target point of each profile.
    targets: [(Profile, u8); 6],
}

impl Default for PositionMemory {
    fn default() -> Self {
        Self {
            order: [NONE; POSITION_MEMORY_ENTRIES],
            slots: vec![StoredPosition::UNUSED; POSITION_MEMORY_ENTRIES],
            targets: Profile::ALL.map(|profile| (profile, NONE)),
        }
    }
}

impl PositionMemory {
    /// Where the positions and the target points are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        let targets = Self::target_regions();
        POSITION_MEMORY.into_iter().chain(targets).collect()
    }

    /// Where the target points are.
    pub(super) fn target_regions() -> [Region; 6] {
        Profile::ALL.map(target_region)
    }

    /// Read the positions and the target points. A number whose position cannot be
    /// read is in [`Self::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, PositionMemoryError> {
        let (slots, _none) = memory.bytes(SLOTS)?.as_chunks();
        let mut positions = Self {
            order: memory.array(ORDER)?,
            slots: slots
                .iter()
                .map(|&bytes| StoredPosition { bytes })
                .collect(),
            ..Self::default()
        };
        for (profile, target) in &mut positions.targets {
            [*target] = memory.array(target_region(*profile))?;
        }
        Ok(positions)
    }

    /// How many positions there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// The positions, each with its number.
    pub fn iter(&self) -> impl Iterator<Item = (PositionNumber, &StoredPosition)> + Clone {
        PositionNumber::all().filter_map(|number| Some((number, self.get(number)?)))
    }

    /// The position with this number, or `None` if there is none or it cannot be
    /// read.
    #[must_use]
    pub fn get(&self, number: PositionNumber) -> Option<&StoredPosition> {
        let (_, position) = self.entry(number).ok()??;
        Some(position)
    }

    /// The position with this number, to change it, or `None` if there is none or
    /// it cannot be read.
    pub fn get_mut(&mut self, number: PositionNumber) -> Option<&mut StoredPosition> {
        let (slot, _) = self.entry(number).ok()??;
        self.slots.get_mut(usize::from(slot))
    }

    /// The numbers whose position cannot be read, each as a
    /// [`PositionMemoryError::Entry`]. [`Self::store`] keeps their bytes.
    pub fn unreadable(&self) -> impl Iterator<Item = PositionMemoryError> {
        PositionNumber::all().filter_map(|number| self.entry(number).err())
    }

    /// Give `position` this number, in place of what has it now. A target point
    /// with this number then leads to `position`.
    pub fn set(&mut self, number: PositionNumber, position: StoredPosition) {
        let own = self.slot(number).ok().flatten();
        let free = || (0..NONE).find(|slot| !self.order.contains(slot));
        let Some(slot) = own.or_else(free) else {
            return;
        };
        if own.is_none() {
            // A target point can be left from an earlier position in this slot.
            self.clear_targets(slot);
        }
        if let Some(stored) = self.slots.get_mut(usize::from(slot))
            && let Some(row) = self.order.get_mut(number.row())
        {
            *stored = position;
            *row = slot;
        }
    }

    /// Give `position` the first number that has none, and return the number.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Full`] when there is no such number.
    pub fn add(&mut self, position: StoredPosition) -> Result<PositionNumber, PositionMemoryError> {
        let mut rows = PositionNumber::all().zip(&self.order);
        let (number, _none) = rows
            .find(|(_, slot)| **slot == NONE)
            .ok_or(PositionMemoryError::Full)?;
        self.set(number, position);
        Ok(number)
    }

    /// Take out the position with this number, and return it. The others keep their
    /// numbers. If it is the target point of a profile, that profile has none any
    /// more.
    ///
    /// As at the radio, the slot keeps the bytes until another position takes it.
    ///
    /// Returns `None` if there is no position, and also for one that cannot be
    /// read. That one is taken out as well.
    pub fn remove(&mut self, number: PositionNumber) -> Option<StoredPosition> {
        let position = self.get(number).cloned();
        if let Ok(Some(slot)) = self.slot(number) {
            self.clear_targets(slot);
        }
        *self.order.get_mut(number.row())? = NONE;
        position
    }

    /// The number of the position that the navigation leads to in `profile`, or
    /// `None` if the profile has no target point.
    #[must_use]
    pub fn target(&self, profile: Profile) -> Option<PositionNumber> {
        let (_, target) = self.targets.iter().find(|(other, _)| *other == profile)?;
        PositionNumber::all().find(|&number| self.slot(number) == Ok(Some(*target)))
    }

    /// Let the navigation lead to the position with this number in `profile`, or
    /// nowhere.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::Empty`] for a number without a position, and
    /// [`PositionMemoryError::Entry`] for one whose position cannot be read.
    pub fn set_target(
        &mut self,
        profile: Profile,
        number: Option<PositionNumber>,
    ) -> Result<(), PositionMemoryError> {
        let slot = match number {
            None => NONE,
            Some(number) => {
                let entry = self.entry(number)?;
                entry.ok_or(PositionMemoryError::Empty { number })?.0
            }
        };
        for (other, target) in &mut self.targets {
            if *other == profile {
                *target = slot;
            }
        }
        Ok(())
    }

    /// Store the positions and the target points. What was not changed keeps its
    /// bytes.
    ///
    /// # Errors
    ///
    /// Returns [`PositionMemoryError::NotRead`] when `memory` does not hold them;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), PositionMemoryError> {
        let targets = Profile::ALL.map(target_region);
        let places: Vec<Region> = targets.into_iter().chain([SLOTS, ORDER]).collect();
        memory.require(&places)?;
        let (slots, _none) = memory.bytes_mut(SLOTS)?.as_chunks_mut();
        for (stored, position) in slots.iter_mut().zip(&self.slots) {
            *stored = position.bytes;
        }
        memory.bytes_mut(ORDER)?.copy_from_slice(&self.order);
        for (profile, target) in self.targets {
            memory.bytes_mut(target_region(profile))?.fill(target);
        }
        Ok(())
    }

    /// The slot and the position of this number, or `None` if it has none.
    fn entry(
        &self,
        number: PositionNumber,
    ) -> Result<Option<(u8, &StoredPosition)>, PositionMemoryError> {
        let unreadable = |source| {
            let source = Box::new(source);
            PositionMemoryError::Entry { number, source }
        };
        let Some(slot) = self.slot(number).map_err(unreadable)? else {
            return Ok(None);
        };
        let Some(position) = self.slots.get(usize::from(slot)) else {
            return Ok(None);
        };
        position.check().map_err(unreadable)?;
        Ok(Some((slot, position)))
    }

    /// Let no profile lead to the position in `slot`.
    fn clear_targets(&mut self, slot: u8) {
        for (_, target) in &mut self.targets {
            if *target == slot {
                *target = NONE;
            }
        }
    }

    /// The slot of this number, or `None` if it has none. A slot belongs to the
    /// first number that has it.
    fn slot(&self, number: PositionNumber) -> Result<Option<u8>, PositionMemoryError> {
        let (earlier, rest) = self.order.split_at(number.row());
        match rest.first() {
            None | Some(&NONE) => Ok(None),
            Some(&slot) if usize::from(slot) >= POSITION_MEMORY_ENTRIES => {
                Err(PositionMemoryError::SlotOutOfRange { slot })
            }
            Some(&slot) if earlier.contains(&slot) => {
                Err(PositionMemoryError::DuplicateSlot { slot })
            }
            Some(&slot) => Ok(Some(slot)),
        }
    }
}

impl fmt::Debug for PositionMemory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let positions: BTreeMap<_, _> = self.iter().collect();
        formatter
            .debug_struct("PositionMemory")
            .field("positions", &positions)
            .field("targets", &Profile::ALL.map(|profile| self.target(profile)))
            .finish_non_exhaustive()
    }
}

/// The slot of the target point of `profile`.
const fn target_region(profile: Profile) -> Region {
    let address = 0x5_0001 + profile.offset();
    Region::const_new(address, address + 1)
}

/// Why the stored positions cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PositionMemoryError {
    /// The positions were not read from the radio.
    #[error("the stored positions were not read: {0}")]
    NotRead(#[from] NotRead),
    /// The position with a number cannot be read.
    #[error("stored position {number}: {source}")]
    Entry {
        /// The number.
        number: PositionNumber,
        /// What is wrong with it.
        source: Box<Self>,
    },
    /// The memory names a slot that does not exist.
    #[error("the memory names slot {slot}, and there are only {POSITION_MEMORY_ENTRIES}")]
    SlotOutOfRange {
        /// The slot.
        slot: u8,
    },
    /// The memory names a slot that a lower number has.
    #[error("the memory names slot {slot}, which a lower number has")]
    DuplicateSlot {
        /// The slot.
        slot: u8,
    },
    /// The memory names a slot that was never used.
    #[error("its slot is empty")]
    EmptySlot,
    /// The stored name is no text.
    #[error(transparent)]
    Name(#[from] StoredTextError),
    /// The stored time, latitude or longitude is none.
    #[error(transparent)]
    Field(#[from] ValidationError),
    /// One of the characters of a symbol is not among `!` to `~`.
    #[error("a symbol has two characters from ! to ~, not the bytes {table:#04X} {code:#04X}")]
    InvalidSymbol {
        /// The character of the table.
        table: u8,
        /// The character of the symbol.
        code: u8,
    },
    /// The altitude is below -500 or above 15,000 meters.
    #[error("the altitude of a position is -500 to 15000 meters, not {meters}")]
    AltitudeOutOfRange {
        /// The altitude.
        meters: i32,
    },
    /// The number is 0 or above 100.
    #[error("the numbers of the stored positions are 1 to {POSITION_MEMORY_ENTRIES}, not {number}")]
    NumberOutOfRange {
        /// The number.
        number: u8,
    },
    /// The number has no position.
    #[error("there is no stored position {number}")]
    Empty {
        /// The number.
        number: PositionNumber,
    },
    /// Every number has a position.
    #[error("each of the {POSITION_MEMORY_ENTRIES} numbers has a position; remove one first")]
    Full,
}
