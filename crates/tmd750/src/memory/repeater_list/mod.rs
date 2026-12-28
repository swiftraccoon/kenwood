//! The D-STAR repeater list (Menu 210), the hotspot list (Menu 230), and the
//! names of the world regions, countries and groups of the repeaters.
//!
//! ```
//! use kenwood_tmd750::memory::repeater_list::{
//!     RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterRecord,
//! };
//! use kenwood_tmd750::memory::{Configuration, StoredText};
//! use kenwood_tmd750::types::DstarCallsign;
//!
//! fn add_hotspot(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut hotspot = RepeaterRecord::hotspot(
//!         DstarCallsign::with_module("W1AW", 'B')?,
//!         RepeaterFrequency::from_mhz_str("433.6125")?,
//!     );
//!     hotspot.set_gateway(Some(DstarCallsign::with_module("W1AW", 'G')?));
//!     hotspot.set_name(StoredText::new("At home")?);
//!
//!     let mut list = RepeaterList::read(memory, RepeaterListKind::Hotspot)?;
//!     let _slot = list.push(hotspot)?;
//!     list.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! [`card`](super::card) reads a list file of the microSD card into the memory,
//! and writes one. [`RepeaterList::nearest_to`] finds the repeaters around a
//! place.
//!
//! A record keeps its slot when others come, go or are moved. The radio
//! remembers the repeater that it uses in DR mode by its slot.
//!
//! # Damaged lists
//!
//! Reading a list never fails because of a record. [`RepeaterList::read`]
//! returns the records that it can read, and [`RepeaterList::unreadable`] names
//! the others and says what is wrong with the order. Records that the order
//! misses come last.
//!
//! The radio takes the list for empty when the order leads to a slot that the
//! list does not have, or to one for a second time. A step up or down in DR
//! mode then stays on the same repeater. [`RepeaterList::mend_order`] gives the
//! list a whole order again.
//!
//! # Stored format of the lists
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x2A000` | 500 pages | 1,500 slots of the repeater list |
//! | `0x493F0` | 2 × 2 | the slots of its first and last repeater |
//! | `0x49400` | 10 pages | 30 slots of the hotspot list |
//! | `0x49DF0` | 2 × 2 | the slots of its first and last hotspot |
//!
//! A page of 256 bytes holds three slots of 80 bytes. A slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 16 | name, a [`StoredText`](super::StoredText) |
//! | 16 | 16 | sub name, a [`StoredText`](super::StoredText) |
//! | 32 | 8 | callsign with the module, filled with NUL |
//! | 40 | 8 | callsign of the gateway, filled with NUL |
//! | 48 | 4 | frequency in hertz |
//! | 52 | 4 | offset in hertz |
//! | 56 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes) |
//! | 60 | 4 | longitude in the same form |
//! | 64 | 1 | bit 2 for south, bit 3 for west; the others are unknown and kept |
//! | 65 | 1 | position: 0 none, 1 approximate, 2 exact |
//! | 66 | 1 | time zone in quarters of an hour from UTC-14:00 on |
//! | 67 | 1 | shift: 0 off, 1 minus, 2 plus |
//! | 68 | 2 | unknown, kept |
//! | 70 | 1 | world region, `0xFF` for none |
//! | 71 | 1 | country, `0xFF` for none |
//! | 72 | 2 | group, `0xFFFF` for none |
//! | 74 | 1 | mode: 0 digital, 1 FM, 2 narrow FM |
//! | 75 | 1 | bit 0 for lockout, bits 1 to 3 for the models TH-D74, TH-D74E and TH-D74A, bit 4 for an empty slot; the others are unknown and kept |
//! | 76 | 2 | the slot of the record before it |
//! | 78 | 2 | the slot of the record after it |
//!
//! Numbers are little-endian, and `0xFFFF` stands for no slot. The radio
//! follows the slots after each record from the stored first one on, and passes
//! over empty ones.
//!
//! # Stored format of the names and voice codes
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x3600` | 150 × 4 | the voice code of each country, filled with NUL |
//! | `0x3A00` | 300 × 4 | the voice code of each group, filled with NUL |
//! | `0x4A000` | 6 × 16 | the name of each world region, a [`StoredText`](super::StoredText) |
//! | `0x4A100` | 150 × 16 | the name of each country, a [`StoredText`](super::StoredText) |
//! | `0x4AB00` | 300 × 16 | the name of each group, a [`StoredText`](super::StoredText) |

use std::fmt;

use checked_newtype::forward_formats;
use nmea_codec::Position;

pub use fields::{
    CountryIndex, GroupIndex, PositionAccuracy, RegionIndex, RepeaterArea, RepeaterFrequency,
    RepeaterMode, RepeaterModels, RepeaterOffset, RepeaterPlace, RepeaterPosition, RepeaterShift,
    UtcOffset,
};
pub use names::{RepeaterNames, VoiceCode};
pub use record::RepeaterRecord;

use super::chain::{Chain, Entries, OrderFault};
use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::{PAGE_SIZE, Place, Region};

pub(super) mod fields;
#[cfg(test)]
pub(super) mod fixtures;
mod names;
mod record;
#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;

/// The bytes of a stored repeater.
pub const REPEATER_RECORD_SIZE: usize = 80;
/// The bytes of a stored name.
pub const REPEATER_TEXT_SIZE: usize = 16;

/// Which of the two lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterListKind {
    /// The repeater list (Menu 210).
    Repeater,
    /// The hotspot list (Menu 230).
    Hotspot,
}

impl RepeaterListKind {
    /// How many records the list has room for.
    #[must_use]
    pub const fn capacity(self) -> u16 {
        match self {
            Self::Repeater => 1500,
            Self::Hotspot => 30,
        }
    }

    /// The pages with the slots.
    const fn table(self) -> Region {
        match self {
            Self::Repeater => Region::const_new(0x2_A000, 0x4_9400),
            Self::Hotspot => Region::const_new(0x4_9400, 0x4_9E00),
        }
    }

    /// The slots of the first and last record, behind the slots of the last
    /// page.
    const fn ends(self) -> Region {
        let end = self.table().end();
        Region::const_new(end - 16, end - 12)
    }
}

impl fmt::Display for RepeaterListKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Repeater => "repeater",
            Self::Hotspot => "hotspot",
        })
    }
}

/// Where a record is stored. The order of the list is another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepeaterSlot {
    kind: RepeaterListKind,
    index: u16,
}

forward_formats!(RepeaterSlot, index: Binary, Octal, LowerHex, UpperHex);

impl TryFrom<(RepeaterListKind, u16)> for RepeaterSlot {
    type Error = RepeaterListError;
    fn try_from((kind, index): (RepeaterListKind, u16)) -> Result<Self, Self::Error> {
        Self::new(kind, index)
    }
}

impl RepeaterSlot {
    /// The slot of `kind` with this number, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::SlotOutOfRange`] from
    /// [`RepeaterListKind::capacity`] on.
    pub const fn new(kind: RepeaterListKind, index: u16) -> Result<Self, RepeaterListError> {
        if index < kind.capacity() {
            Ok(Self { kind, index })
        } else {
            Err(RepeaterListError::SlotOutOfRange { kind, index })
        }
    }

    /// The list.
    #[must_use]
    pub const fn kind(self) -> RepeaterListKind {
        self.kind
    }

    /// The slot number.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.index
    }
}

impl fmt::Display for RepeaterSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} slot {}", self.kind, self.index)
    }
}

/// The repeaters or the hotspots, in the order in which the radio shows them.
///
/// Two lists are equal when they have the same records in the same slots and in
/// the same order, and the same [is wrong](Self::unreadable) with both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterList {
    kind: RepeaterListKind,
    records: Chain<RepeaterRecord, REPEATER_RECORD_SIZE>,
}

impl RepeaterList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions(kind: RepeaterListKind) -> Vec<Region> {
        vec![kind.table()]
    }

    /// A list without records.
    #[must_use]
    pub const fn new(kind: RepeaterListKind) -> Self {
        Self {
            kind,
            records: Chain::new(),
        }
    }

    /// Read one of the lists.
    ///
    /// [`Self::unreadable`] tells what could not be read.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when the list was not read from the radio.
    pub fn read(memory: &Configuration, kind: RepeaterListKind) -> Result<Self, NotRead> {
        let pages = memory.bytes(kind.table())?.chunks(PAGE_SIZE);
        let slots = pages.flat_map(|page| page.as_chunks().0);
        let ends = memory.array(kind.ends())?;
        Ok(Self {
            kind,
            records: Chain::read(slots, ends),
        })
    }

    /// A list of these records in this order, in the slots from 0 on.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::Full`] for more than
    /// [`RepeaterListKind::capacity`].
    pub fn from_records(
        kind: RepeaterListKind,
        records: Vec<RepeaterRecord>,
    ) -> Result<Self, RepeaterListError> {
        if records.len() > usize::from(kind.capacity()) {
            return Err(RepeaterListError::Full { kind });
        }
        Ok(Self {
            kind,
            records: Chain::from_entries(records),
        })
    }

    /// Which of the two lists it is.
    #[must_use]
    pub const fn kind(&self) -> RepeaterListKind {
        self.kind
    }

    /// How many records there are, without those that could not be read.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.iter().count()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.iter().next().is_none()
    }

    /// The records in the order of the list, each with its slot.
    #[must_use]
    pub fn iter(&self) -> RepeaterListIter<'_> {
        RepeaterListIter {
            kind: self.kind,
            records: self.records.iter(),
        }
    }

    /// The records in the order of the list, to change them.
    pub fn iter_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = (RepeaterSlot, &mut RepeaterRecord)> {
        let kind = self.kind;
        let records = self.records.iter_mut();
        records.map(move |(index, record)| (RepeaterSlot { kind, index }, record))
    }

    /// What is wrong with the list that was read: [`RepeaterListError::Record`] for
    /// a record that cannot be read, [`RepeaterListError::NotInOrder`] for one that
    /// the order misses, and [`RepeaterListError::BrokenOrder`].
    pub fn unreadable(&self) -> impl Iterator<Item = RepeaterListError> {
        let kind = self.kind;
        let records = self.records.unreadable();
        let records = records.map(move |(index, source)| RepeaterListError::Record {
            slot: RepeaterSlot { kind, index },
            source: Box::new(source),
        });
        let order = self.records.faults().iter();
        records.chain(order.map(move |fault| match *fault {
            OrderFault::Broken { slot: index } => RepeaterListError::BrokenOrder { kind, index },
            OrderFault::Missed { slot: index } => RepeaterListError::NotInOrder {
                slot: RepeaterSlot { kind, index },
            },
        }))
    }

    /// The record in `slot`, or `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: RepeaterSlot) -> Option<&RepeaterRecord> {
        let found = self.iter().find(|(stored, _)| *stored == slot);
        found.map(|(_, record)| record)
    }

    /// The record in `slot`, to change it.
    pub fn get_mut(&mut self, slot: RepeaterSlot) -> Option<&mut RepeaterRecord> {
        let found = self.iter_mut().find(|(stored, _)| *stored == slot);
        found.map(|(_, record)| record)
    }

    /// The records whose [position](RepeaterRecord::position) is known, the
    /// nearest to `here` first.
    ///
    /// At the radio this is the choice Nearby Repeaters of `FROM`, which has at
    /// most 20 of them within 160 km. This puts band A in DR mode with the nearest
    /// repeater that it can use:
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::dr::DrSelection;
    /// use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
    /// use kenwood_tmd750::{Band, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let here = radio.read_position().await?.ok_or("no GPS fix yet")?.position();
    /// let report = radio
    ///     .change_memory("before.d750", move |memory| {
    ///         let list = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
    ///         let profile = memory.active_profile()?;
    ///         let mut nearest = list.nearest_to(here).into_iter();
    ///         // An analog one, or one on a frequency that band A does not receive, is
    ///         // refused and changes nothing.
    ///         let used = nearest.find(|near| {
    ///             let repeater = DrSelection::new(near.slot);
    ///             repeater.activate(memory, profile, Band::A).is_ok()
    ///         });
    ///         let used = used.ok_or("no repeater for band A")?;
    ///         Ok((used.record.callsign(), used.kilometers))
    ///     })
    ///     .await?;
    /// let (callsign, kilometers) = report.into_value();
    /// println!("{callsign}, {kilometers:.0} km");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A [`Place`] becomes a [`Position`] with [`Position::from`].
    #[must_use]
    pub fn nearest_to(&self, here: Position) -> Vec<NearRepeater<'_>> {
        let placed = self.iter().filter_map(|(slot, record)| {
            let place = Place::from(record.position()?);
            Some(NearRepeater {
                slot,
                record,
                kilometers: here.distance_km(place.into()),
            })
        });
        let mut nearest: Vec<_> = placed.collect();
        nearest.sort_by(|one, other| one.kilometers.total_cmp(&other.kilometers));
        nearest
    }

    /// Add a record at the end of the list, and return its slot.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::Full`] for a list without a free slot.
    pub fn push(&mut self, record: RepeaterRecord) -> Result<RepeaterSlot, RepeaterListError> {
        self.insert(record, None)
    }

    /// Add a record in front of the one in the slot `next`, and return its slot.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NoRecord`] when there is none in `next`, and
    /// [`RepeaterListError::Full`] for a list without a free slot.
    pub fn insert_before(
        &mut self,
        next: RepeaterSlot,
        record: RepeaterRecord,
    ) -> Result<RepeaterSlot, RepeaterListError> {
        self.require(next)?;
        self.insert(record, Some(next.index))
    }

    /// Take the record out of `slot` and return it.
    ///
    /// A record that could not be read is gone too, but `None` is returned, as for
    /// an empty slot.
    pub fn remove(&mut self, slot: RepeaterSlot) -> Option<RepeaterRecord> {
        if slot.kind == self.kind {
            self.records.remove(slot.index)
        } else {
            None
        }
    }

    /// Move the record in `slot` in front of the one in the slot `next`. Both keep
    /// their slots.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NoRecord`] when there is none in one of them.
    pub fn move_before(
        &mut self,
        slot: RepeaterSlot,
        next: RepeaterSlot,
    ) -> Result<(), RepeaterListError> {
        self.require(slot)?;
        self.require(next)?;
        self.records.relocate(slot.index, Some(next.index));
        Ok(())
    }

    /// Move the record in `slot` to the end of the list. It keeps its slot.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NoRecord`] when there is none.
    pub fn move_to_end(&mut self, slot: RepeaterSlot) -> Result<(), RepeaterListError> {
        self.require(slot)?;
        self.records.relocate(slot.index, None);
        Ok(())
    }

    /// Take the present order for the one to store.
    ///
    /// This mends the order of a list with [`RepeaterListError::BrokenOrder`] or
    /// [`RepeaterListError::NotInOrder`], so that the radio shows every record
    /// again. Whatever adds, removes or moves a record does the same.
    pub fn mend_order(&mut self) {
        self.records.mend_order();
    }

    /// Take out every record, those that could not be read too.
    pub fn clear(&mut self) {
        self.records = Chain::new();
    }

    /// Lock out every repeater of `area`, or let the DR scan stop at them again.
    /// Returns how many repeaters there are.
    ///
    /// The radio stores no lockout for a group. It sets that of each repeater in
    /// it, as this function does.
    pub fn set_locked_out(&mut self, area: RepeaterArea, locked_out: bool) -> usize {
        let records = self.records.iter_mut().map(|(_, record)| record);
        let inside = records.filter(|record| record.place().is_some_and(|it| area.contains(it)));
        inside
            .map(|record| record.set_locked_out(locked_out))
            .count()
    }

    /// Store the list in place of the one that `memory` holds.
    ///
    /// An unchanged list alters no byte. A changed one alters the changed records,
    /// the slot numbers beside a record that came, went or was moved, and slot
    /// numbers that were wrong.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold the list; it then stays as
    /// it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory, self.kind)? == *self {
            return Ok(());
        }
        let pages = memory.bytes_mut(self.kind.table())?.chunks_mut(PAGE_SIZE);
        let ends = self
            .records
            .write(pages.flat_map(|page| page.as_chunks_mut().0));
        memory.bytes_mut(self.kind.ends())?.copy_from_slice(&ends);
        Ok(())
    }

    fn insert(
        &mut self,
        record: RepeaterRecord,
        next: Option<u16>,
    ) -> Result<RepeaterSlot, RepeaterListError> {
        let kind = self.kind;
        let free = self.records.first_free(kind.capacity());
        let index = free.ok_or(RepeaterListError::Full { kind })?;
        self.records.insert(index, record, next);
        Ok(RepeaterSlot { kind, index })
    }

    fn require(&self, slot: RepeaterSlot) -> Result<(), RepeaterListError> {
        if slot.kind == self.kind && self.records.uses(slot.index) {
            Ok(())
        } else {
            Err(RepeaterListError::NoRecord {
                kind: self.kind,
                slot,
            })
        }
    }
}

impl IntoIterator for RepeaterList {
    type Item = (RepeaterSlot, RepeaterRecord);
    type IntoIter = std::vec::IntoIter<Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        let kind = self.kind;
        let records = self.records.into_entries();
        let records = records.map(|(index, record)| (RepeaterSlot { kind, index }, record));
        records.collect::<Vec<_>>().into_iter()
    }
}

impl<'a> IntoIterator for &'a RepeaterList {
    type Item = (RepeaterSlot, &'a RepeaterRecord);
    type IntoIter = RepeaterListIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A record of [`RepeaterList::nearest_to`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NearRepeater<'a> {
    /// Its slot, which [`DrSelection::new`](super::dr::DrSelection::new) takes.
    pub slot: RepeaterSlot,
    /// The repeater or hotspot.
    pub record: &'a RepeaterRecord,
    /// How far away it is, in kilometers.
    pub kilometers: f64,
}

/// The records of a [`RepeaterList`] in its order, each with its slot.
#[derive(Debug, Clone)]
pub struct RepeaterListIter<'a> {
    kind: RepeaterListKind,
    records: Entries<'a, RepeaterRecord, REPEATER_RECORD_SIZE>,
}

impl<'a> Iterator for RepeaterListIter<'a> {
    type Item = (RepeaterSlot, &'a RepeaterRecord);
    fn next(&mut self) -> Option<Self::Item> {
        let kind = self.kind;
        let (index, record) = self.records.next()?;
        Some((RepeaterSlot { kind, index }, record))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.records.size_hint()
    }
}

impl DoubleEndedIterator for RepeaterListIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let kind = self.kind;
        let (index, record) = self.records.next_back()?;
        Some((RepeaterSlot { kind, index }, record))
    }
}

impl std::iter::FusedIterator for RepeaterListIter<'_> {}

/// Why a repeater or a hotspot, one of its fields or its list is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RepeaterListError {
    /// The list has [`RepeaterListKind::capacity`] slots.
    #[error("{kind} slot {index} is outside the list's {capacity} slots", capacity = kind.capacity())]
    SlotOutOfRange {
        /// The list.
        kind: RepeaterListKind,
        /// The slot that was asked for.
        index: u16,
    },
    /// The list has no record in a slot.
    #[error("the {kind} list has no record in {slot}")]
    NoRecord {
        /// The list.
        kind: RepeaterListKind,
        /// The slot.
        slot: RepeaterSlot,
    },
    /// The list has room for [`RepeaterListKind::capacity`] records.
    #[error("the {kind} list has room for {capacity} records", capacity = kind.capacity())]
    Full {
        /// The list.
        kind: RepeaterListKind,
    },
    /// A frequency is no multiple of 5 or 6.25 kHz from 30 kHz to 1399.995 MHz.
    #[error("{hertz} Hz is no multiple of 5 or 6.25 kHz from 30 kHz to 1399.995 MHz")]
    Frequency {
        /// The frequency.
        hertz: u32,
    },
    /// An offset is no multiple of 5 or 6.25 kHz up to 99.995 MHz.
    #[error("the offset {hertz} Hz is no multiple of 5 or 6.25 kHz up to 99.995 MHz")]
    Offset {
        /// The offset.
        hertz: u32,
    },
    /// An offset is above [`RepeaterFrequency::max_offset`].
    #[error("the offset {offset} is above {max}, the highest one on {frequency}", max = frequency.max_offset())]
    OffsetTooLarge {
        /// The offset.
        offset: RepeaterOffset,
        /// The frequency of the repeater.
        frequency: RepeaterFrequency,
    },
    /// A text is no frequency in megahertz with at most six decimals.
    #[error("{text:?} is not a decimal megahertz value with at most six fractional digits")]
    InvalidMegahertzText {
        /// The text.
        text: String,
    },
    /// A time zone is no quarter of an hour from UTC-14:00 to UTC+14:00.
    #[error("UTC offset {minutes} minutes is not a multiple of 15 from -840 to 840")]
    UtcOffsetOutOfRange {
        /// The minutes east of UTC.
        minutes: i16,
    },
    /// There is no world region, country or group with this number.
    #[error("there is no {table} {index}: there are {count}, counted from 0")]
    IndexOutOfRange {
        /// `world region`, `country` or `group`.
        table: &'static str,
        /// The number.
        index: u32,
        /// How many there are.
        count: u32,
    },
    /// A voice code has more than four characters, or another one than `A` to
    /// `Z` and `0` to `9`.
    #[error("voice code {code:?} is not up to four uppercase letters and digits")]
    InvalidVoiceCode {
        /// The code.
        code: String,
    },
    /// The stored callsign of a repeater or gateway is no
    /// [`DstarCallsign`](crate::types::DstarCallsign).
    #[error("the {field} {bytes:02X?} is not one to eight of A to Z, 0 to 9, / and space")]
    MalformedCallsign {
        /// `callsign` or `gateway`.
        field: &'static str,
        /// Its bytes.
        bytes: [u8; 8],
    },
    /// A stored field has a value without a known meaning.
    #[error("the {field} has the unknown value {value}")]
    UnknownValue {
        /// The field.
        field: &'static str,
        /// The value.
        value: u8,
    },
    /// A stored position is no place on the earth.
    #[error(transparent)]
    Position(#[from] ValidationError),
    /// A stored record cannot be read.
    #[error("{slot}: {source}")]
    Record {
        /// The slot of the record.
        slot: RepeaterSlot,
        /// What is wrong with it.
        source: Box<Self>,
    },
    /// The stored order does not lead to a record, so the radio does not show it.
    #[error("the order of the list does not lead to {slot}")]
    NotInOrder {
        /// The slot of the record.
        slot: RepeaterSlot,
    },
    /// The stored order leads to a slot that the list does not have, or to one for
    /// a second time. The radio then takes the list for empty.
    #[error("the order of the {kind} list breaks off at slot {index}")]
    BrokenOrder {
        /// The list.
        kind: RepeaterListKind,
        /// The number of that slot.
        index: u16,
    },
    /// The repeater list was to be a file of hotspots, or the hotspot list one of
    /// repeaters.
    #[error("the {kind} list belongs into another file")]
    OtherList {
        /// The list.
        kind: RepeaterListKind,
    },
    /// A record without a [place](RepeaterRecord::place) was to be in a file of
    /// repeaters.
    #[error("the record has no world region, country and group")]
    NoPlace,
}
