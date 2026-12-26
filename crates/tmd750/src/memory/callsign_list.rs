//! The D-STAR callsign list (Menu 220): up to 300 callsigns to call, each with
//! a name and a memo.
//!
//! ```
//! use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
//! use kenwood_tmd750::memory::{Configuration, StoredText};
//! use kenwood_tmd750::types::StoredCallsign;
//!
//! fn add_headquarters(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut list = CallsignList::read(memory)?;
//!     list.push(CallsignEntry::new(
//!         StoredText::new("Headquarters")?,
//!         StoredCallsign::new("W1AW")?,
//!         StoredText::new("Newington")?,
//!     )?)?;
//!     list.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! [`card`](super::card) turns the list into a file for the microSD card, and
//! back.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x25000` | 300 × 64 | the slots |
//! | `0x493F4` | 2 | the slot of the first entry |
//! | `0x493F6` | 2 | the slot of the last entry |
//!
//! A slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 16 | name, a [`StoredText`] |
//! | 16 | 8 | callsign, filled with NUL |
//! | 24 | 32 | memo, a [`StoredText`] |
//! | 56 | 3 | unknown, kept |
//! | 59 | 1 | 0 for an entry, `0xFF` for an empty slot |
//! | 60 | 2 | the slot of the entry before it |
//! | 62 | 2 | the slot of the entry after it |
//!
//! The numbers of slots are little-endian, and `0xFFFF` stands for none. An
//! empty slot has NUL in its first 56 bytes and `0xFF` in the others.
//!
//! How the radio shows an entry that a program stored is unverified.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::chain::{self, ChainFault, Linked};
use super::{Configuration, NotRead, StoredText, StoredTextError};
use crate::types::{Region, StoredCallsign};

#[cfg(test)]
#[path = "callsign_list_tests.rs"]
mod tests;

/// The entries that the list has room for.
pub const CALLSIGN_LIST_CAPACITY: u16 = 300;
/// The bytes of a stored entry.
pub const CALLSIGN_ENTRY_SIZE: usize = 64;
/// The bytes of a stored name.
pub const CALLSIGN_NAME_SIZE: usize = 16;
/// The bytes of a stored memo.
pub const CALLSIGN_MEMO_SIZE: usize = 32;

const SLOTS: Region = Region::const_new(0x2_5000, 0x2_9B00);
const ENDS: Region = Region::const_new(0x4_93F4, 0x4_93F8);

const NAME: usize = 0;
const CALLSIGN: usize = 16;
const MEMO: usize = 24;
const STATE: usize = 59;
const LINKS: usize = 60;

/// What an empty slot holds.
const EMPTY_SLOT: [u8; CALLSIGN_ENTRY_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// Where an entry is stored: 0 to 299. The order of the list is another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallsignSlot(u16);

checked_integer_traits!(CallsignSlot, u16, index, CallsignListError);

impl CallsignSlot {
    /// The slot with this number.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::SlotOutOfRange`] from
    /// [`CALLSIGN_LIST_CAPACITY`] on.
    pub const fn new(index: u16) -> Result<Self, CallsignListError> {
        if index < CALLSIGN_LIST_CAPACITY {
            Ok(Self(index))
        } else {
            Err(CallsignListError::SlotOutOfRange { index })
        }
    }

    /// The slot number.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.0
    }
}

impl fmt::Display for CallsignSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "callsign list slot {}", self.0)
    }
}

/// A callsign to call, with its name and memo.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CallsignEntry {
    bytes: [u8; CALLSIGN_ENTRY_SIZE],
}

impl CallsignEntry {
    /// An entry with this name, callsign and memo.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::MalformedCallsign`] for a callsign that is
    /// not graphic ASCII and spaces, filled with NUL.
    pub fn new(
        name: StoredText<CALLSIGN_NAME_SIZE>,
        callsign: StoredCallsign,
        memo: StoredText<CALLSIGN_MEMO_SIZE>,
    ) -> Result<Self, CallsignListError> {
        let mut entry = Self { bytes: EMPTY_SLOT };
        entry.put(STATE, &[0]);
        entry.set_name(name);
        entry.set_callsign(callsign)?;
        entry.set_memo(memo);
        Ok(entry)
    }

    /// The entry that a slot stores, or `None` for an empty slot.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::Text`] for a name or memo that is no
    /// [`StoredText`], and [`CallsignListError::MalformedCallsign`] as
    /// [`Self::new`] does.
    pub fn from_bytes(bytes: [u8; CALLSIGN_ENTRY_SIZE]) -> Result<Option<Self>, CallsignListError> {
        let entry = Self { bytes };
        if entry.bytes.get(STATE).is_none_or(|&state| state != 0) {
            return Ok(None);
        }
        let _name = StoredText::<CALLSIGN_NAME_SIZE>::from_bytes(entry.field(NAME))?;
        let _memo = StoredText::<CALLSIGN_MEMO_SIZE>::from_bytes(entry.field(MEMO))?;
        check_callsign(entry.field(CALLSIGN))?;
        Ok(Some(entry))
    }

    /// The bytes that its slot stores, the unknown ones too. In an entry of a
    /// [`CallsignList`] the slots before and after it are `0xFFFF`, because the
    /// list knows the order.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; CALLSIGN_ENTRY_SIZE] {
        self.bytes
    }

    /// The name.
    #[must_use]
    pub fn name(&self) -> StoredText<CALLSIGN_NAME_SIZE> {
        StoredText::validated(self.field(NAME))
    }

    /// The callsign.
    #[must_use]
    pub fn callsign(&self) -> StoredCallsign {
        StoredCallsign::from_bytes(self.field(CALLSIGN))
    }

    /// The memo.
    #[must_use]
    pub fn memo(&self) -> StoredText<CALLSIGN_MEMO_SIZE> {
        StoredText::validated(self.field(MEMO))
    }

    /// Change the name.
    pub fn set_name(&mut self, name: StoredText<CALLSIGN_NAME_SIZE>) {
        self.put(NAME, name.as_bytes());
    }

    /// Change the callsign.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::MalformedCallsign`] as [`Self::new`] does,
    /// and leaves the entry as it was.
    pub fn set_callsign(&mut self, callsign: StoredCallsign) -> Result<(), CallsignListError> {
        check_callsign(*callsign.as_bytes())?;
        self.put(CALLSIGN, callsign.as_bytes());
        Ok(())
    }

    /// Change the memo.
    pub fn set_memo(&mut self, memo: StoredText<CALLSIGN_MEMO_SIZE>) {
        self.put(MEMO, memo.as_bytes());
    }

    fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        let mut field = [0; N];
        for (destination, source) in field.iter_mut().zip(self.bytes.iter().skip(offset)) {
            *destination = *source;
        }
        field
    }

    fn put(&mut self, offset: usize, value: &[u8]) {
        for (destination, source) in self.bytes.iter_mut().skip(offset).zip(value) {
            *destination = *source;
        }
    }
}

impl Linked for CallsignEntry {
    fn links(&self) -> [Option<u16>; 2] {
        chain::pair_from(self.field(LINKS))
    }

    fn set_links(&mut self, links: [Option<u16>; 2]) {
        self.put(LINKS, &chain::pair_bytes(links));
    }
}

/// The callsigns to call, in the order in which the radio shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallsignList {
    entries: Vec<(CallsignSlot, CallsignEntry)>,
}

impl CallsignList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![SLOTS, ENDS]
    }

    /// A list without entries.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Read the list.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NotRead`] when the list was not read,
    /// [`CallsignListError::Entry`] for an entry that
    /// [`CallsignEntry::from_bytes`] refuses, and
    /// [`CallsignListError::ChainBroken`], [`CallsignListError::EndsMismatch`]
    /// or [`CallsignListError::UnchainedEntry`] when the stored order does not
    /// lead through every entry.
    pub fn read(memory: &Configuration) -> Result<Self, CallsignListError> {
        let (stored, _none) = memory.bytes(SLOTS)?.as_chunks();
        let ends = chain::pair_from(memory.array(ENDS)?);
        let mut slots = Vec::with_capacity(stored.len());
        for (index, bytes) in (0..CALLSIGN_LIST_CAPACITY).zip(stored) {
            let entry =
                CallsignEntry::from_bytes(*bytes).map_err(|source| CallsignListError::Entry {
                    slot: CallsignSlot(index),
                    source: Box::new(source),
                })?;
            slots.push(entry);
        }
        let entries = chain::follow(slots, ends).map_err(|fault| match fault {
            ChainFault::Broken { index } => CallsignListError::ChainBroken { index },
            ChainFault::EndsMismatch { chain, stored } => {
                CallsignListError::EndsMismatch { chain, stored }
            }
            ChainFault::Unchained { index } => CallsignListError::UnchainedEntry { index },
        })?;
        Ok(Self {
            entries: entries
                .into_iter()
                .map(|(index, entry)| (CallsignSlot(index), entry))
                .collect(),
        })
    }

    /// A list of these entries in this order.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::TooManyEntries`] for more than
    /// [`CALLSIGN_LIST_CAPACITY`].
    pub fn from_entries(entries: Vec<CallsignEntry>) -> Result<Self, CallsignListError> {
        let mut list = Self::new();
        list.arrange(entries)?;
        Ok(list)
    }

    /// How many entries there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries in the order of the list, each with its slot.
    #[must_use]
    pub fn iter(&self) -> CallsignListIter<'_> {
        CallsignListIter(self.entries.iter())
    }

    /// The entry in `slot`, or `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: CallsignSlot) -> Option<&CallsignEntry> {
        let entry = self.entries.iter().find(|(stored, _)| *stored == slot);
        entry.map(|(_, entry)| entry)
    }

    /// The entry in `slot`, to change it.
    pub fn get_mut(&mut self, slot: CallsignSlot) -> Option<&mut CallsignEntry> {
        let entry = self.entries.iter_mut().find(|(stored, _)| *stored == slot);
        entry.map(|(_, entry)| entry)
    }

    /// Add an entry at the end of the list.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::TooManyEntries`] for a full list, which
    /// stays as it was.
    pub fn push(&mut self, entry: CallsignEntry) -> Result<(), CallsignListError> {
        self.insert(self.len(), entry)
    }

    /// Add an entry in front of the one at `position`, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::TooManyEntries`] for a full list and
    /// [`CallsignListError::NoSuchPosition`] for a position past the end. The
    /// list then stays as it was.
    pub fn insert(
        &mut self,
        position: usize,
        entry: CallsignEntry,
    ) -> Result<(), CallsignListError> {
        self.check_position(position, self.len() + 1)?;
        let mut entries = self.to_entries();
        entries.insert(position, entry);
        self.arrange(entries)
    }

    /// Take out the entry at `position`, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NoSuchPosition`] when the list is shorter.
    pub fn remove(&mut self, position: usize) -> Result<CallsignEntry, CallsignListError> {
        self.check_position(position, self.len())?;
        let mut entries = self.to_entries();
        let entry = entries.remove(position);
        self.arrange(entries)?;
        Ok(entry)
    }

    /// Store the list in place of the one that `memory` holds.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NotRead`] when `memory` does not hold the
    /// list; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), CallsignListError> {
        memory.require(&Self::regions())?;
        let order: Vec<u16> = self.entries.iter().map(|(slot, _)| slot.0).collect();
        let (slots, _none) = memory.bytes_mut(SLOTS)?.as_chunks_mut();
        slots.fill(EMPTY_SLOT);
        for ((slot, entry), links) in self.entries.iter().zip(chain::links(&order)) {
            let mut entry = entry.clone();
            entry.set_links(links);
            if let Some(stored) = slots.get_mut(usize::from(slot.0)) {
                *stored = entry.bytes;
            }
        }
        memory
            .bytes_mut(ENDS)?
            .copy_from_slice(&chain::pair_bytes(chain::ends(&order)));
        Ok(())
    }

    const fn check_position(&self, position: usize, end: usize) -> Result<(), CallsignListError> {
        if position < end {
            Ok(())
        } else {
            Err(CallsignListError::NoSuchPosition {
                position,
                count: self.len(),
            })
        }
    }

    fn to_entries(&self) -> Vec<CallsignEntry> {
        self.entries
            .iter()
            .map(|(_, entry)| entry.clone())
            .collect()
    }

    /// Take these entries in this order, in the slots from 0 on.
    fn arrange(&mut self, entries: Vec<CallsignEntry>) -> Result<(), CallsignListError> {
        let count = entries.len();
        if count > usize::from(CALLSIGN_LIST_CAPACITY) {
            return Err(CallsignListError::TooManyEntries { count });
        }
        self.entries = (0..CALLSIGN_LIST_CAPACITY)
            .zip(entries)
            .map(|(index, mut entry)| {
                entry.set_links([None, None]);
                (CallsignSlot(index), entry)
            })
            .collect();
        Ok(())
    }
}

impl TryFrom<Vec<CallsignEntry>> for CallsignList {
    type Error = CallsignListError;
    fn try_from(entries: Vec<CallsignEntry>) -> Result<Self, Self::Error> {
        Self::from_entries(entries)
    }
}

impl IntoIterator for CallsignList {
    type Item = (CallsignSlot, CallsignEntry);
    type IntoIter = std::vec::IntoIter<Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a CallsignList {
    type Item = (CallsignSlot, &'a CallsignEntry);
    type IntoIter = CallsignListIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The entries of a [`CallsignList`] in its order, each with its slot.
#[derive(Debug, Clone)]
pub struct CallsignListIter<'a>(std::slice::Iter<'a, (CallsignSlot, CallsignEntry)>);

impl<'a> Iterator for CallsignListIter<'a> {
    type Item = (CallsignSlot, &'a CallsignEntry);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(slot, entry)| (*slot, entry))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for CallsignListIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(slot, entry)| (*slot, entry))
    }
}

impl ExactSizeIterator for CallsignListIter<'_> {}
impl std::iter::FusedIterator for CallsignListIter<'_> {}

/// Why the callsign list cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallsignListError {
    /// The list was not read from the radio.
    #[error("the callsign list was not read: {0}")]
    NotRead(#[from] NotRead),
    /// The list has [`CALLSIGN_LIST_CAPACITY`] slots.
    #[error("callsign list slot {index} is outside the list's 300 slots")]
    SlotOutOfRange {
        /// The slot that was asked for.
        index: u16,
    },
    /// The list has no entry at this position.
    #[error(
        "the callsign list has {count} entries, so none at position {position}, counted from 0"
    )]
    NoSuchPosition {
        /// The position that was asked for.
        position: usize,
        /// How many entries the list has.
        count: usize,
    },
    /// A name or a memo has no stored form, or its bytes are none.
    #[error(transparent)]
    Text(#[from] StoredTextError),
    /// A callsign is not graphic ASCII and spaces, filled with NUL.
    #[error("callsign field {bytes:02X?} is not graphic ASCII or space followed by NUL padding")]
    MalformedCallsign {
        /// Its bytes.
        bytes: [u8; 8],
    },
    /// A stored entry cannot be read.
    #[error("{slot}: {source}")]
    Entry {
        /// The slot of the entry.
        slot: CallsignSlot,
        /// What is wrong with it.
        source: Box<Self>,
    },
    /// The order leads to an empty slot, to no slot, to an entry a second time,
    /// or to one that names another entry before it.
    #[error("the callsign list chain is broken at slot {index}")]
    ChainBroken {
        /// The slot that the order leads to.
        index: u16,
    },
    /// The order ends at another entry than the stored last one.
    #[error("the callsign list chain ends at {chain:?}, not the stored last slot {stored:?}")]
    EndsMismatch {
        /// The slot where the order ends.
        chain: Option<u16>,
        /// The stored slot of the last entry.
        stored: Option<u16>,
    },
    /// The order misses an entry.
    #[error("callsign list slot {index} holds an entry outside the list chain")]
    UnchainedEntry {
        /// The slot of the entry.
        index: u16,
    },
    /// The list has room for [`CALLSIGN_LIST_CAPACITY`] entries.
    #[error("{count} entries exceed the callsign list's 300 slots")]
    TooManyEntries {
        /// How many there would be.
        count: usize,
    },
}

/// Refuse what is not graphic ASCII and spaces, filled with NUL.
fn check_callsign(field: [u8; 8]) -> Result<(), CallsignListError> {
    if StoredCallsign::from_bytes(field).is_padded_text() {
        Ok(())
    } else {
        Err(CallsignListError::MalformedCallsign { bytes: field })
    }
}
