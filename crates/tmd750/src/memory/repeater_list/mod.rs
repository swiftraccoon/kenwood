//! The D-STAR repeater list (Menu 210) and the hotspot list (Menu 230), and the
//! names and voice codes of their regions, countries and groups.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::repeater_list::{
//!     RepeaterFrequency, RepeaterList, RepeaterListKind,
//! };
//!
//! fn move_the_first(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut list = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
//!     if let Some((_slot, record)) = list.iter_mut().next() {
//!         record.set_frequency(RepeaterFrequency::from_mhz_str("145.67")?);
//!     }
//!     list.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! [`card`](super::card) turns the records into the rows of a file for the
//! microSD card, and stores such rows in records.
//!
//! No list with hotspots in it has been seen, so it is unverified that the
//! radio stores them in the form of the repeaters.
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
//! | 0 | 16 | name, a [`StoredText`] |
//! | 16 | 16 | sub name, a [`StoredText`] |
//! | 32 | 8 | callsign with the module, filled with NUL |
//! | 40 | 8 | callsign of the gateway, filled with NUL |
//! | 48 | 4 | frequency in hertz |
//! | 52 | 4 | offset in hertz |
//! | 56 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes) |
//! | 60 | 4 | longitude in the same form |
//! | 64 | 1 | bit 2 for south, bit 3 for west; the others are unknown and kept |
//! | 65 | 1 | how good the position is: 1 approximate, 2 exact |
//! | 66 | 1 | time zone in quarters of an hour from UTC-14:00 on |
//! | 67 | 1 | shift: 1 minus, 2 plus |
//! | 68 | 2 | unknown, kept |
//! | 70 | 1 | world region, `0xFF` for none |
//! | 71 | 1 | country, `0xFF` for none |
//! | 72 | 2 | group, `0xFFFF` for none |
//! | 74 | 1 | unknown, kept |
//! | 75 | 1 | bit 4 for an empty slot, bits 3 to 1 for the models TH-D74A, TH-D74E and TH-D74; the others are unknown and kept |
//! | 76 | 2 | the slot of the record before it |
//! | 78 | 2 | the slot of the record after it |
//!
//! Numbers are little-endian, and `0xFFFF` stands for no slot.
//!
//! # Stored format of the names and voice codes
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x3600` | 150 × 4 | the voice code of each country |
//! | `0x3A00` | 300 × 4 | the voice code of each group |
//! | `0x4A000` | 6 × 16 | the name of each world region, a [`StoredText`] |
//! | `0x4A100` | 150 × 16 | the name of each country, a [`StoredText`] |
//! | `0x4AB00` | 300 × 16 | the name of each group, a [`StoredText`] |

use std::fmt;

use checked_newtype::forward_formats;

pub use record::{
    CountryIndex, GroupIndex, PositionAccuracy, RegionIndex, RepeaterFrequency, RepeaterModels,
    RepeaterPosition, RepeaterRecord, RepeaterShift, UnnamedPositionAccuracy, UnnamedRepeaterShift,
    UtcOffset,
};

use super::chain::{self, ChainFault, Linked};
use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::error::ValidationError;
use crate::types::{PAGE_SIZE, Region};

#[cfg(test)]
pub(in crate::memory) mod fixtures;
mod record;
#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;

/// The bytes of a stored repeater.
pub const REPEATER_RECORD_SIZE: usize = 80;
/// The bytes of a stored name.
pub const REPEATER_TEXT_SIZE: usize = 16;
/// The bytes of a stored voice code.
pub const VOICE_CODE_SIZE: usize = 4;

const REGION_NAMES: Region = Region::const_new(0x4_A000, 0x4_A060);
const COUNTRY_NAMES: Region = Region::const_new(0x4_A100, 0x4_AA60);
const GROUP_NAMES: Region = Region::const_new(0x4_AB00, 0x4_BDC0);
const COUNTRY_VOICES: Region = Region::const_new(0x3600, 0x3858);
const GROUP_VOICES: Region = Region::const_new(0x3A00, 0x3EB0);

/// The short code of a country or group, such as `JPN` or `JA1`: up to four
/// capital letters and digits.
///
/// It is filled with NUL; `0xFF` is read as filling too. What the radio does
/// with a code is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceCode([u8; VOICE_CODE_SIZE]);

impl VoiceCode {
    /// No code.
    pub const EMPTY: Self = Self([0; VOICE_CODE_SIZE]);

    /// The code with these letters and digits; an empty text is
    /// [`Self::EMPTY`].
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::InvalidVoiceCode`] for more than four
    /// characters or another one than `A` to `Z` and `0` to `9`.
    pub fn new(code: &str) -> Result<Self, RepeaterListError> {
        if code.len() > VOICE_CODE_SIZE || !code.bytes().all(is_voice_byte) {
            return Err(RepeaterListError::InvalidVoiceCode {
                code: code.to_owned(),
            });
        }
        let mut bytes = [0; VOICE_CODE_SIZE];
        for (destination, source) in bytes.iter_mut().zip(code.bytes()) {
            *destination = source;
        }
        Ok(Self(bytes))
    }

    /// The code that these bytes store.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::MalformedVoiceCode`] unless they are
    /// capital letters and digits, filled with NUL or `0xFF`.
    pub fn from_bytes(bytes: [u8; VOICE_CODE_SIZE]) -> Result<Self, RepeaterListError> {
        let length = code_length(&bytes);
        let padded = bytes
            .get(length..)
            .is_some_and(|padding| padding.iter().all(|&byte| byte == 0 || byte == 0xFF));
        if padded {
            Ok(Self(bytes))
        } else {
            Err(RepeaterListError::MalformedVoiceCode { bytes })
        }
    }

    /// The code, or an empty text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0
            .get(..code_length(&self.0))
            .and_then(|code| std::str::from_utf8(code).ok())
            .unwrap_or_default()
    }

    /// The bytes that store it.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; VOICE_CODE_SIZE] {
        &self.0
    }

    /// Whether there is no code.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        code_length(&self.0) == 0
    }
}

impl fmt::Display for VoiceCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

const fn is_voice_byte(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

/// How many letters and digits come first.
fn code_length(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&byte| !is_voice_byte(byte))
        .unwrap_or(bytes.len())
}

/// What an empty slot holds.
const EMPTY_SLOT: [u8; REPEATER_RECORD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, //
    0xFB, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF,
];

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterList {
    kind: RepeaterListKind,
    entries: Vec<(RepeaterSlot, RepeaterRecord)>,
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
            entries: Vec::new(),
        }
    }

    /// Read one of the lists.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NotRead`] when the list was not read,
    /// [`RepeaterListError::Record`] for a record that
    /// [`RepeaterRecord::from_bytes`] refuses, and
    /// [`RepeaterListError::ChainBroken`], [`RepeaterListError::EndsMismatch`]
    /// or [`RepeaterListError::UnchainedRecord`] when the stored order does not
    /// lead through every record.
    pub fn read(memory: &Configuration, kind: RepeaterListKind) -> Result<Self, RepeaterListError> {
        let table = memory.bytes(kind.table())?;
        let ends = chain::pair_from(memory.array(kind.ends())?);
        let stored = table.chunks(PAGE_SIZE).flat_map(|page| page.as_chunks().0);
        let mut slots = Vec::with_capacity(usize::from(kind.capacity()));
        for (index, bytes) in (0..kind.capacity()).zip(stored) {
            let record =
                RepeaterRecord::from_bytes(*bytes).map_err(|source| RepeaterListError::Record {
                    slot: RepeaterSlot { kind, index },
                    source: Box::new(source),
                })?;
            slots.push(record);
        }
        let entries = chain::follow(slots, ends).map_err(|fault| match fault {
            ChainFault::Broken { index } => RepeaterListError::ChainBroken { kind, index },
            ChainFault::EndsMismatch { chain, stored } => RepeaterListError::EndsMismatch {
                kind,
                chain,
                stored,
            },
            ChainFault::Unchained { index } => RepeaterListError::UnchainedRecord { kind, index },
        })?;
        Ok(Self {
            kind,
            entries: entries
                .into_iter()
                .map(|(index, record)| (RepeaterSlot { kind, index }, record))
                .collect(),
        })
    }

    /// A list of these records in this order.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::TooManyRecords`] for more than
    /// [`RepeaterListKind::capacity`].
    pub fn from_records(
        kind: RepeaterListKind,
        records: Vec<RepeaterRecord>,
    ) -> Result<Self, RepeaterListError> {
        let mut list = Self::new(kind);
        list.arrange(records)?;
        Ok(list)
    }

    /// Which of the two lists it is.
    #[must_use]
    pub const fn kind(&self) -> RepeaterListKind {
        self.kind
    }

    /// How many records there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The records in the order of the list, each with its slot.
    #[must_use]
    pub fn iter(&self) -> RepeaterListIter<'_> {
        RepeaterListIter(self.entries.iter())
    }

    /// The records in the order of the list, to change them.
    pub fn iter_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = (RepeaterSlot, &mut RepeaterRecord)> + ExactSizeIterator
    {
        self.entries
            .iter_mut()
            .map(|(slot, record)| (*slot, record))
    }

    /// The record in `slot`, or `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: RepeaterSlot) -> Option<&RepeaterRecord> {
        let entry = self.entries.iter().find(|(stored, _)| *stored == slot);
        entry.map(|(_, record)| record)
    }

    /// The record in `slot`, to change it.
    pub fn get_mut(&mut self, slot: RepeaterSlot) -> Option<&mut RepeaterRecord> {
        let entry = self.entries.iter_mut().find(|(stored, _)| *stored == slot);
        entry.map(|(_, record)| record)
    }

    /// Add a record at the end of the list.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::TooManyRecords`] for a full list, which
    /// stays as it was.
    pub fn push(&mut self, record: RepeaterRecord) -> Result<(), RepeaterListError> {
        self.insert(self.len(), record)
    }

    /// Add a record in front of the one at `position`, counted from 0. The
    /// records then lie in the slots from 0 on, in the order of the list.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::TooManyRecords`] for a full list and
    /// [`RepeaterListError::NoSuchPosition`] for a position past the end. The
    /// list then stays as it was.
    pub fn insert(
        &mut self,
        position: usize,
        record: RepeaterRecord,
    ) -> Result<(), RepeaterListError> {
        self.check_position(position, self.len() + 1)?;
        let mut records = self.to_records();
        records.insert(position, record);
        self.arrange(records)
    }

    /// Take out the record at `position`, counted from 0. The others then lie
    /// in the slots from 0 on, in the order of the list.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NoSuchPosition`] when the list is shorter.
    pub fn remove(&mut self, position: usize) -> Result<RepeaterRecord, RepeaterListError> {
        self.check_position(position, self.len())?;
        let mut records = self.to_records();
        let record = records.remove(position);
        self.arrange(records)?;
        Ok(record)
    }

    /// Store the list in place of the one that `memory` holds. A slot that is
    /// empty before and after stays as it is.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NotRead`] when `memory` does not hold the
    /// list; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), RepeaterListError> {
        let order: Vec<u16> = self.entries.iter().map(|(slot, _)| slot.index).collect();
        let mut records = vec![None; usize::from(self.kind.capacity())];
        for ((slot, record), links) in self.entries.iter().zip(chain::links(&order)) {
            let mut record = record.clone();
            record.set_links(links);
            if let Some(place) = records.get_mut(usize::from(slot.index)) {
                *place = Some(record.to_bytes());
            }
        }
        let slots = memory
            .bytes_mut(self.kind.table())?
            .chunks_mut(PAGE_SIZE)
            .flat_map(|page| page.as_chunks_mut().0);
        for (slot, record) in slots.zip(records) {
            if let Some(record) = record {
                *slot = record;
            } else if !record::is_empty_slot(slot) {
                *slot = EMPTY_SLOT;
            }
        }
        memory
            .bytes_mut(self.kind.ends())?
            .copy_from_slice(&chain::pair_bytes(chain::ends(&order)));
        Ok(())
    }

    const fn check_position(&self, position: usize, end: usize) -> Result<(), RepeaterListError> {
        if position < end {
            Ok(())
        } else {
            Err(RepeaterListError::NoSuchPosition {
                kind: self.kind,
                position,
                count: self.len(),
            })
        }
    }

    fn to_records(&self) -> Vec<RepeaterRecord> {
        self.iter().map(|(_, record)| record.clone()).collect()
    }

    /// Take these records in this order, in the slots from 0 on.
    fn arrange(&mut self, records: Vec<RepeaterRecord>) -> Result<(), RepeaterListError> {
        let kind = self.kind;
        let count = records.len();
        if count > usize::from(kind.capacity()) {
            return Err(RepeaterListError::TooManyRecords { kind, count });
        }
        self.entries = (0..kind.capacity())
            .zip(records)
            .map(|(index, mut record)| {
                record.set_links([None, None]);
                (RepeaterSlot { kind, index }, record)
            })
            .collect();
        Ok(())
    }
}

impl TryFrom<(RepeaterListKind, Vec<RepeaterRecord>)> for RepeaterList {
    type Error = RepeaterListError;
    fn try_from(
        (kind, records): (RepeaterListKind, Vec<RepeaterRecord>),
    ) -> Result<Self, Self::Error> {
        Self::from_records(kind, records)
    }
}

impl IntoIterator for RepeaterList {
    type Item = (RepeaterSlot, RepeaterRecord);
    type IntoIter = std::vec::IntoIter<Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a RepeaterList {
    type Item = (RepeaterSlot, &'a RepeaterRecord);
    type IntoIter = RepeaterListIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The records of a [`RepeaterList`] in its order, each with its slot.
#[derive(Debug, Clone)]
pub struct RepeaterListIter<'a>(std::slice::Iter<'a, (RepeaterSlot, RepeaterRecord)>);

impl<'a> Iterator for RepeaterListIter<'a> {
    type Item = (RepeaterSlot, &'a RepeaterRecord);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(slot, record)| (*slot, record))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for RepeaterListIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(slot, record)| (*slot, record))
    }
}

impl ExactSizeIterator for RepeaterListIter<'_> {}
impl std::iter::FusedIterator for RepeaterListIter<'_> {}

/// The names of the world regions, countries and groups that a
/// [`RepeaterRecord`] refers to, and the voice codes of the countries and
/// groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterNames {
    regions: Vec<StoredText<REPEATER_TEXT_SIZE>>,
    countries: Vec<StoredText<REPEATER_TEXT_SIZE>>,
    groups: Vec<StoredText<REPEATER_TEXT_SIZE>>,
    country_voices: Vec<VoiceCode>,
    group_voices: Vec<VoiceCode>,
}

impl RepeaterNames {
    /// Where the names and codes are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![
            COUNTRY_VOICES,
            GROUP_VOICES,
            REGION_NAMES,
            COUNTRY_NAMES,
            GROUP_NAMES,
        ]
    }

    /// Read the names and codes.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NotRead`] when they were not read,
    /// [`RepeaterListError::MalformedName`] for a name that is no
    /// [`StoredText`], and [`RepeaterListError::MalformedVoiceCode`] for a code
    /// that [`VoiceCode::from_bytes`] refuses.
    pub fn read(memory: &Configuration) -> Result<Self, RepeaterListError> {
        Ok(Self {
            regions: read_names(memory, REGION_NAMES)?,
            countries: read_names(memory, COUNTRY_NAMES)?,
            groups: read_names(memory, GROUP_NAMES)?,
            country_voices: read_voices(memory, COUNTRY_VOICES)?,
            group_voices: read_voices(memory, GROUP_VOICES)?,
        })
    }

    /// The name of a world region.
    #[must_use]
    pub fn region(&self, index: RegionIndex) -> &StoredText<REPEATER_TEXT_SIZE> {
        named(&self.regions, usize::from(index.get()))
    }

    /// The name of a country.
    #[must_use]
    pub fn country(&self, index: CountryIndex) -> &StoredText<REPEATER_TEXT_SIZE> {
        named(&self.countries, usize::from(index.get()))
    }

    /// The name of a group.
    #[must_use]
    pub fn group(&self, index: GroupIndex) -> &StoredText<REPEATER_TEXT_SIZE> {
        named(&self.groups, usize::from(index.get()))
    }

    /// Change the name of a world region.
    pub fn set_region(&mut self, index: RegionIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.regions, usize::from(index.get()), name);
    }

    /// Change the name of a country.
    pub fn set_country(&mut self, index: CountryIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.countries, usize::from(index.get()), name);
    }

    /// Change the name of a group.
    pub fn set_group(&mut self, index: GroupIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.groups, usize::from(index.get()), name);
    }

    /// The voice code of a country.
    #[must_use]
    pub fn country_voice(&self, index: CountryIndex) -> &VoiceCode {
        self.country_voices
            .get(usize::from(index.get()))
            .unwrap_or(&VoiceCode::EMPTY)
    }

    /// The voice code of a group.
    #[must_use]
    pub fn group_voice(&self, index: GroupIndex) -> &VoiceCode {
        self.group_voices
            .get(usize::from(index.get()))
            .unwrap_or(&VoiceCode::EMPTY)
    }

    /// Change the voice code of a country.
    pub fn set_country_voice(&mut self, index: CountryIndex, code: VoiceCode) {
        if let Some(entry) = self.country_voices.get_mut(usize::from(index.get())) {
            *entry = code;
        }
    }

    /// Change the voice code of a group.
    pub fn set_group_voice(&mut self, index: GroupIndex, code: VoiceCode) {
        if let Some(entry) = self.group_voices.get_mut(usize::from(index.get())) {
            *entry = code;
        }
    }

    /// Store the names and codes in place of those that `memory` holds.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NotRead`] when `memory` does not hold them;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), RepeaterListError> {
        memory.require(&Self::regions())?;
        for (region, names) in [
            (REGION_NAMES, &self.regions),
            (COUNTRY_NAMES, &self.countries),
            (GROUP_NAMES, &self.groups),
        ] {
            let (stored, _none) = memory.bytes_mut(region)?.as_chunks_mut();
            for (stored, name) in stored.iter_mut().zip(names) {
                *stored = *name.as_bytes();
            }
        }
        for (region, codes) in [
            (COUNTRY_VOICES, &self.country_voices),
            (GROUP_VOICES, &self.group_voices),
        ] {
            let (stored, _none) = memory.bytes_mut(region)?.as_chunks_mut();
            for (stored, code) in stored.iter_mut().zip(codes) {
                *stored = *code.as_bytes();
            }
        }
        Ok(())
    }
}

/// Why a list, a record, a name or a voice code cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RepeaterListError {
    /// The list or the names were not read from the radio.
    #[error("the repeaters, the hotspots or their names were not read: {0}")]
    NotRead(#[from] NotRead),
    /// The list has [`RepeaterListKind::capacity`] slots.
    #[error("{kind} slot {index} is outside the list's {capacity} slots", capacity = kind.capacity())]
    SlotOutOfRange {
        /// The list.
        kind: RepeaterListKind,
        /// The slot that was asked for.
        index: u16,
    },
    /// The list has no record at this position.
    #[error("the {kind} list has {count} records, so none at position {position}, counted from 0")]
    NoSuchPosition {
        /// The list.
        kind: RepeaterListKind,
        /// The position that was asked for.
        position: usize,
        /// How many records the list has.
        count: usize,
    },
    /// A name has no stored form, or its bytes are none.
    #[error(transparent)]
    Text(#[from] StoredTextError),
    /// The stored name of a region, country or group is no [`StoredText`].
    #[error("the name at {address:#07X} is not text followed by NUL padding")]
    MalformedName {
        /// Where the name is stored.
        address: u32,
    },
    /// A voice code has more than four characters, or another one than `A` to
    /// `Z` and `0` to `9`.
    #[error("voice code {code:?} is not up to four uppercase letters and digits")]
    InvalidVoiceCode {
        /// The code.
        code: String,
    },
    /// A stored voice code is not capital letters and digits, filled with NUL
    /// or `0xFF`.
    #[error("voice code {bytes:02X?} is not uppercase letters and digits followed by padding")]
    MalformedVoiceCode {
        /// Its bytes.
        bytes: [u8; VOICE_CODE_SIZE],
    },
    /// A callsign is not graphic ASCII and spaces, filled with NUL.
    #[error("callsign field {bytes:02X?} is not graphic ASCII or space followed by NUL padding")]
    MalformedCallsign {
        /// Its bytes.
        bytes: [u8; 8],
    },
    /// A number is higher than the radio can store.
    #[error("{field} {value} is outside its domain (maximum {max})")]
    FieldOutOfRange {
        /// What the number stands for.
        field: &'static str,
        /// The number.
        value: u32,
        /// The highest number.
        max: u32,
    },
    /// A stored position is no place on the earth.
    #[error(transparent)]
    Position(#[from] ValidationError),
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
    /// A stored record cannot be read.
    #[error("{slot}: {source}")]
    Record {
        /// The slot of the record.
        slot: RepeaterSlot,
        /// What is wrong with it.
        source: Box<Self>,
    },
    /// The order leads to an empty slot, to no slot, to a record a second time,
    /// or to one that names another record before it.
    #[error("the {kind} list chain is broken at slot {index}")]
    ChainBroken {
        /// The list.
        kind: RepeaterListKind,
        /// The slot that the order leads to.
        index: u16,
    },
    /// The order ends at another record than the stored last one.
    #[error("the {kind} list chain ends at {chain:?}, not the stored last slot {stored:?}")]
    EndsMismatch {
        /// The list.
        kind: RepeaterListKind,
        /// The slot where the order ends.
        chain: Option<u16>,
        /// The stored slot of the last record.
        stored: Option<u16>,
    },
    /// The order misses a record.
    #[error("{kind} slot {index} holds a record outside the list chain")]
    UnchainedRecord {
        /// The list.
        kind: RepeaterListKind,
        /// The slot of the record.
        index: u16,
    },
    /// The list has room for [`RepeaterListKind::capacity`] records.
    #[error("{count} records exceed the {kind} list's {capacity} slots", capacity = kind.capacity())]
    TooManyRecords {
        /// The list.
        kind: RepeaterListKind,
        /// How many there would be.
        count: usize,
    },
}

/// The names of a table.
fn read_names(
    memory: &Configuration,
    table: Region,
) -> Result<Vec<StoredText<REPEATER_TEXT_SIZE>>, RepeaterListError> {
    let (stored, _none) = memory.bytes(table)?.as_chunks();
    let addresses = (table.start()..).step_by(REPEATER_TEXT_SIZE);
    addresses
        .zip(stored)
        .map(|(address, bytes)| {
            StoredText::from_bytes(*bytes)
                .map_err(|_malformed| RepeaterListError::MalformedName { address })
        })
        .collect()
}

/// The voice codes of a table.
fn read_voices(memory: &Configuration, table: Region) -> Result<Vec<VoiceCode>, RepeaterListError> {
    let (stored, _none) = memory.bytes(table)?.as_chunks();
    stored
        .iter()
        .map(|bytes| VoiceCode::from_bytes(*bytes))
        .collect()
}

fn named(
    names: &[StoredText<REPEATER_TEXT_SIZE>],
    index: usize,
) -> &StoredText<REPEATER_TEXT_SIZE> {
    names.get(index).unwrap_or(&StoredText::EMPTY)
}

fn rename(
    names: &mut [StoredText<REPEATER_TEXT_SIZE>],
    index: usize,
    name: StoredText<REPEATER_TEXT_SIZE>,
) {
    if let Some(entry) = names.get_mut(index) {
        *entry = name;
    }
}
