//! The D-STAR callsign list (Menu 220): up to 300 callsigns to call, each with
//! a name and a memo.
//!
//! ```
//! use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
//! use kenwood_tmd750::memory::{Configuration, StoredText};
//! use kenwood_tmd750::types::DstarCallsign;
//!
//! fn add_headquarters(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut list = CallsignList::read(memory)?;
//!     let _slot = list.upsert(CallsignEntry::new(
//!         StoredText::new("Headquarters")?,
//!         DstarCallsign::new("W1AW")?,
//!         StoredText::new("Newington")?,
//!     ))?;
//!     list.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! [`card`](super::card) reads a list file of the microSD card into the memory,
//! and writes one.
//!
//! # Damaged lists
//!
//! Reading the list never fails because of an entry. [`CallsignList::read`]
//! returns the entries that it can read, and [`CallsignList::unreadable`] names
//! the others and says what is wrong with the order. Entries that the order
//! misses come last.
//!
//! The radio erases the whole list when the order leads to a slot that the list
//! does not have, or goes round in a circle. [`CallsignList::mend_order`] gives
//! the list a whole order again.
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
//! | 56 | 3 | unknown, kept; `0xFF` in a new entry |
//! | 59 | 1 | 0 for an entry; any other value, usually `0xFF`, for an empty slot |
//! | 60 | 2 | the slot of the entry before it |
//! | 62 | 2 | the slot of the entry after it |
//!
//! The numbers of slots are little-endian, and `0xFFFF` stands for none. The
//! radio follows the slots after each entry from the stored first one on, and
//! passes over empty ones.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::chain::{Chain, Entries, Linked, NO_LINKS, OrderFault};
use super::{Configuration, NotRead, StoredText};
use crate::types::{DstarCallsign, Region, StoredCallsign};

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

/// The state of a slot with an entry.
const IN_USE: u8 = 0;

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
    /// What the slot holds, with [`NO_LINKS`] at the end. The callsign is in order.
    bytes: [u8; CALLSIGN_ENTRY_SIZE],
}

impl CallsignEntry {
    /// An entry with this name, callsign and memo.
    #[must_use]
    pub fn new(
        name: StoredText<CALLSIGN_NAME_SIZE>,
        callsign: DstarCallsign,
        memo: StoredText<CALLSIGN_MEMO_SIZE>,
    ) -> Self {
        let mut entry = Self { bytes: EMPTY_SLOT };
        entry.put(STATE, &[IN_USE]);
        entry.set_name(name);
        entry.set_callsign(callsign);
        entry.set_memo(memo);
        entry
    }

    /// The entry that a slot holds, or `None` for an empty slot.
    ///
    /// The last four bytes, the slots before and after it, belong to the list. They
    /// are no part of the entry.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::MalformedCallsign`] for a callsign that is no
    /// [`DstarCallsign`].
    pub fn from_bytes(bytes: [u8; CALLSIGN_ENTRY_SIZE]) -> Result<Option<Self>, CallsignListError> {
        if Self::is_empty_slot(&bytes) {
            Ok(None)
        } else {
            Self::from_slot(bytes).map(Some)
        }
    }

    /// What the slot of the entry holds, with `0xFFFF` for the slots before and
    /// after it.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; CALLSIGN_ENTRY_SIZE] {
        self.bytes
    }

    /// The name.
    ///
    /// A list file for the card can leave half a character at the end of a name or
    /// memo. That is left out here, and stored until the text is changed.
    #[must_use]
    pub fn name(&self) -> StoredText<CALLSIGN_NAME_SIZE> {
        StoredText::start_of(self.field(NAME))
    }

    /// The callsign.
    #[must_use]
    pub fn callsign(&self) -> DstarCallsign {
        self.read_callsign()
            .unwrap_or_else(|_| unreachable!("an entry holds no callsign that was not checked"))
    }

    /// The memo.
    #[must_use]
    pub fn memo(&self) -> StoredText<CALLSIGN_MEMO_SIZE> {
        StoredText::start_of(self.field(MEMO))
    }

    /// Change the name.
    pub fn set_name(&mut self, name: StoredText<CALLSIGN_NAME_SIZE>) {
        self.put(NAME, name.as_bytes());
    }

    /// Change the callsign.
    pub fn set_callsign(&mut self, callsign: DstarCallsign) {
        self.put(CALLSIGN, &callsign.to_bytes());
    }

    /// Change the memo.
    pub fn set_memo(&mut self, memo: StoredText<CALLSIGN_MEMO_SIZE>) {
        self.put(MEMO, memo.as_bytes());
    }

    /// The callsign as it is stored, for a list file.
    pub(in crate::memory) fn stored_callsign(&self) -> StoredCallsign {
        StoredCallsign::from_bytes(self.field(CALLSIGN))
    }

    fn read_callsign(&self) -> Result<DstarCallsign, CallsignListError> {
        let bytes = self.field(CALLSIGN);
        DstarCallsign::try_from(StoredCallsign::from_bytes(bytes))
            .map_err(|_refused| CallsignListError::MalformedCallsign { bytes })
    }

    fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        let field = self.bytes.get(offset..).and_then(<[u8]>::first_chunk);
        field.copied().unwrap_or([0; N])
    }

    fn put(&mut self, offset: usize, value: &[u8]) {
        for (stored, new) in self.bytes.iter_mut().skip(offset).zip(value) {
            *stored = *new;
        }
    }
}

impl Linked<CALLSIGN_ENTRY_SIZE> for CallsignEntry {
    type Error = CallsignListError;

    const EMPTY_SLOT: [u8; CALLSIGN_ENTRY_SIZE] = EMPTY_SLOT;

    fn is_empty_slot(stored: &[u8; CALLSIGN_ENTRY_SIZE]) -> bool {
        stored.get(STATE).is_none_or(|&state| state != IN_USE)
    }

    fn from_slot(mut stored: [u8; CALLSIGN_ENTRY_SIZE]) -> Result<Self, Self::Error> {
        if let Some(links) = stored.last_chunk_mut() {
            *links = NO_LINKS;
        }
        let entry = Self { bytes: stored };
        let _callsign = entry.read_callsign()?;
        Ok(entry)
    }

    fn to_slot(&self) -> [u8; CALLSIGN_ENTRY_SIZE] {
        self.bytes
    }
}

/// The callsigns to call, in the order in which the radio shows them.
///
/// A callsign is in the list once, as in the editor of the radio. A list that
/// was read can have one twice, because the radio takes that from a list file.
///
/// Two lists are equal when they have the same entries in the same slots and in
/// the same order, and the same [is wrong](Self::unreadable) with both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallsignList {
    entries: Chain<CallsignEntry, CALLSIGN_ENTRY_SIZE>,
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
            entries: Chain::new(),
        }
    }

    /// Read the list.
    ///
    /// [`Self::unreadable`] tells what could not be read.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when the list was not read from the radio.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let (slots, _none) = memory.bytes(SLOTS)?.as_chunks();
        Ok(Self {
            entries: Chain::read(slots, memory.array(ENDS)?),
        })
    }

    /// A list of these entries in this order, in the slots from 0 on.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::Full`] for more than
    /// [`CALLSIGN_LIST_CAPACITY`], and [`CallsignListError::DuplicateCallsign`] for
    /// two entries with one callsign.
    pub fn from_entries(entries: Vec<CallsignEntry>) -> Result<Self, CallsignListError> {
        let mut list = Self::new();
        for entry in entries {
            let _slot = list.push(entry)?;
        }
        Ok(list)
    }

    /// The list of a file, which has room for as many entries as this one and can
    /// have a callsign twice.
    pub(super) fn from_rows(entries: Vec<CallsignEntry>) -> Self {
        Self {
            entries: Chain::from_entries(entries),
        }
    }

    /// How many entries there are, without those that could not be read.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.iter().count()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.iter().next().is_none()
    }

    /// The entries in the order of the list, each with its slot.
    #[must_use]
    pub fn iter(&self) -> CallsignListIter<'_> {
        CallsignListIter(self.entries.iter())
    }

    /// What is wrong with the list that was read: [`CallsignListError::Entry`] for
    /// an entry that cannot be read, [`CallsignListError::NotInOrder`] for one that
    /// the order misses, and [`CallsignListError::BrokenOrder`].
    pub fn unreadable(&self) -> impl Iterator<Item = CallsignListError> {
        let entries = self.entries.unreadable();
        let entries = entries.map(|(index, source)| CallsignListError::Entry {
            slot: CallsignSlot(index),
            source: Box::new(source),
        });
        let order = self.entries.faults().iter();
        entries.chain(order.map(|fault| match *fault {
            OrderFault::Broken { slot } => CallsignListError::BrokenOrder { index: slot },
            OrderFault::Missed { slot } => CallsignListError::NotInOrder {
                slot: CallsignSlot(slot),
            },
        }))
    }

    /// The entry in `slot`, or `None` for an empty slot.
    ///
    /// To change it, change a copy and [`replace`](Self::replace) the entry with
    /// it.
    #[must_use]
    pub fn get(&self, slot: CallsignSlot) -> Option<&CallsignEntry> {
        let found = self.iter().find(|(stored, _)| *stored == slot);
        found.map(|(_, entry)| entry)
    }

    /// The slot of the first entry with this callsign.
    #[must_use]
    pub fn find(&self, callsign: DstarCallsign) -> Option<CallsignSlot> {
        let found = self.iter().find(|(_, entry)| entry.callsign() == callsign);
        found.map(|(slot, _)| slot)
    }

    /// Put an entry in the place of the one with the same callsign, or at the end
    /// of the list when there is none. Returns its slot.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::Full`] for a list without a free slot.
    pub fn upsert(&mut self, entry: CallsignEntry) -> Result<CallsignSlot, CallsignListError> {
        match self.find(entry.callsign()) {
            Some(slot) => {
                self.put(slot, entry);
                Ok(slot)
            }
            None => self.insert(entry, None),
        }
    }

    /// Add an entry at the end of the list, and return its slot.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::DuplicateCallsign`] for a callsign that the
    /// list has, and [`CallsignListError::Full`] for a list without a free slot.
    pub fn push(&mut self, entry: CallsignEntry) -> Result<CallsignSlot, CallsignListError> {
        self.check_new(entry.callsign())?;
        self.insert(entry, None)
    }

    /// Add an entry in front of the one in the slot `next`, and return its slot.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NoEntry`] when there is none in `next`, and the
    /// errors of [`Self::push`].
    pub fn insert_before(
        &mut self,
        next: CallsignSlot,
        entry: CallsignEntry,
    ) -> Result<CallsignSlot, CallsignListError> {
        self.require(next)?;
        self.check_new(entry.callsign())?;
        self.insert(entry, Some(next.0))
    }

    /// Put an entry, which can have another callsign, in the place of the one in
    /// `slot`.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NoEntry`] when there is none, and
    /// [`CallsignListError::DuplicateCallsign`] for the callsign of another entry.
    pub fn replace(
        &mut self,
        slot: CallsignSlot,
        entry: CallsignEntry,
    ) -> Result<(), CallsignListError> {
        let replaced = self.get(slot).ok_or(CallsignListError::NoEntry { slot })?;
        if replaced.callsign() != entry.callsign() {
            self.check_new(entry.callsign())?;
        }
        self.put(slot, entry);
        Ok(())
    }

    /// Take the entry out of `slot` and return it.
    ///
    /// An entry that could not be read is gone too, but `None` is returned, as for
    /// an empty slot.
    pub fn remove(&mut self, slot: CallsignSlot) -> Option<CallsignEntry> {
        self.entries.remove(slot.0)
    }

    /// Move the entry in `slot` in front of the one in the slot `next`. Both keep
    /// their slots.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NoEntry`] when there is none in one of them.
    pub fn move_before(
        &mut self,
        slot: CallsignSlot,
        next: CallsignSlot,
    ) -> Result<(), CallsignListError> {
        self.require(slot)?;
        self.require(next)?;
        self.entries.relocate(slot.0, Some(next.0));
        Ok(())
    }

    /// Move the entry in `slot` to the end of the list. It keeps its slot.
    ///
    /// # Errors
    ///
    /// Returns [`CallsignListError::NoEntry`] when there is none.
    pub fn move_to_end(&mut self, slot: CallsignSlot) -> Result<(), CallsignListError> {
        self.require(slot)?;
        self.entries.relocate(slot.0, None);
        Ok(())
    }

    /// Take the present order for the one to store.
    ///
    /// This mends the order of a list with [`CallsignListError::BrokenOrder`] or
    /// [`CallsignListError::NotInOrder`], so that the radio shows every entry
    /// again. Whatever adds, removes or moves an entry does the same.
    pub fn mend_order(&mut self) {
        self.entries.mend_order();
    }

    /// Take out every entry, those that could not be read too.
    pub fn clear(&mut self) {
        self.entries = Chain::new();
    }

    /// Store the list in place of the one that `memory` holds.
    ///
    /// An unchanged list alters no byte. A changed one alters the changed entries,
    /// the slot numbers beside an entry that came, went or was moved, and slot
    /// numbers that were wrong.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold the list; it then stays as
    /// it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        let (slots, _none) = memory.bytes_mut(SLOTS)?.as_chunks_mut();
        let ends = self.entries.write(slots);
        memory.bytes_mut(ENDS)?.copy_from_slice(&ends);
        Ok(())
    }

    fn check_new(&self, callsign: DstarCallsign) -> Result<(), CallsignListError> {
        self.find(callsign).map_or(Ok(()), |slot| {
            Err(CallsignListError::DuplicateCallsign { callsign, slot })
        })
    }

    fn require(&self, slot: CallsignSlot) -> Result<(), CallsignListError> {
        if self.entries.uses(slot.0) {
            Ok(())
        } else {
            Err(CallsignListError::NoEntry { slot })
        }
    }

    fn insert(
        &mut self,
        entry: CallsignEntry,
        next: Option<u16>,
    ) -> Result<CallsignSlot, CallsignListError> {
        let free = self.entries.first_free(CALLSIGN_LIST_CAPACITY);
        let index = free.ok_or(CallsignListError::Full)?;
        self.entries.insert(index, entry, next);
        Ok(CallsignSlot(index))
    }

    fn put(&mut self, slot: CallsignSlot, entry: CallsignEntry) {
        let found = self.entries.iter_mut().find(|(index, _)| *index == slot.0);
        if let Some((_, replaced)) = found {
            *replaced = entry;
        }
    }
}

impl Default for CallsignList {
    fn default() -> Self {
        Self::new()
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
        let entries = self.entries.into_entries();
        let entries = entries.map(|(index, entry)| (CallsignSlot(index), entry));
        entries.collect::<Vec<_>>().into_iter()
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
pub struct CallsignListIter<'a>(Entries<'a, CallsignEntry, CALLSIGN_ENTRY_SIZE>);

impl<'a> Iterator for CallsignListIter<'a> {
    type Item = (CallsignSlot, &'a CallsignEntry);
    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|(slot, entry)| (CallsignSlot(slot), entry))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for CallsignListIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let entry = self.0.next_back();
        entry.map(|(slot, entry)| (CallsignSlot(slot), entry))
    }
}

impl std::iter::FusedIterator for CallsignListIter<'_> {}

/// Why the callsign list or one of its entries is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallsignListError {
    /// The list has [`CALLSIGN_LIST_CAPACITY`] slots.
    #[error("callsign list slot {index} is outside the list's 300 slots")]
    SlotOutOfRange {
        /// The slot that was asked for.
        index: u16,
    },
    /// The list has no entry in a slot.
    #[error("there is no entry in {slot}")]
    NoEntry {
        /// The slot.
        slot: CallsignSlot,
    },
    /// The list has room for [`CALLSIGN_LIST_CAPACITY`] entries.
    #[error("the callsign list has room for 300 entries")]
    Full,
    /// The list has the callsign already.
    #[error("{callsign} is in {slot} already")]
    DuplicateCallsign {
        /// The callsign.
        callsign: DstarCallsign,
        /// The slot of the entry that has it.
        slot: CallsignSlot,
    },
    /// A stored callsign is no [`DstarCallsign`].
    #[error("the callsign {bytes:02X?} is not one to eight of A to Z, 0 to 9, / and space")]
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
    /// The stored order does not lead to an entry, so the radio does not show it.
    #[error("the order of the list does not lead to {slot}")]
    NotInOrder {
        /// The slot of the entry.
        slot: CallsignSlot,
    },
    /// The stored order leads to a slot that the list does not have, or to one for
    /// a second time. The radio erases such a list.
    #[error("the order of the callsign list breaks off at slot {index}")]
    BrokenOrder {
        /// The number of that slot.
        index: u16,
    },
}
