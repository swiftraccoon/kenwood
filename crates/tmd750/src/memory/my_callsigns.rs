//! The own callsigns for D-STAR of one profile.

use std::fmt;

use super::{Configuration, NotRead, StoredText};
use crate::types::{DstarSlot, Profile, Region};

#[cfg(test)]
#[path = "my_callsigns_tests.rs"]
mod tests;

/// Where PM Off keeps the number of the selected entry.
pub(crate) const MY_CALLSIGN_SELECTION_ADDRESS: u32 = 0x5_0003;
/// Where PM Off keeps its first entry.
pub(crate) const MY_CALLSIGN_LIST_ADDRESS: u32 = 0x5_0004;
/// The bytes of an entry: the callsign, then the memo.
pub(crate) const MY_CALLSIGN_ENTRY_SIZE: u32 = 12;

const ENTRY_SIZE: usize = 12;
/// The selection and the entries of PM Off.
const REGION: Region = Region::const_new(
    MY_CALLSIGN_SELECTION_ADDRESS,
    MY_CALLSIGN_LIST_ADDRESS + 6 * MY_CALLSIGN_ENTRY_SIZE,
);

/// The six own callsigns for D-STAR (Menu 610) of a profile, each with a memo
/// of four characters, and which of them the radio uses.
///
/// ```
/// use kenwood_tmd750::memory::{Configuration, MyCallsignList, NotRead};
/// use kenwood_tmd750::types::Profile;
///
/// /// Print the own callsigns of PM Off, with a star before the one in use.
/// fn print(memory: &Configuration) -> Result<(), NotRead> {
///     let list = MyCallsignList::read(memory, Profile::PmOff)?;
///     for entry in list.iter() {
///         let in_use = list.selected() == Some(entry.slot());
///         println!("{} {entry}", if in_use { '*' } else { ' ' });
///     }
///     Ok(())
/// }
/// ```
///
/// To change them, store the settings from [`Setting::DvMyCallsign`] on, or use
/// [`Radio::set_dstar_callsign`] and [`Radio::set_dstar_slot`], which need no
/// programming mode. The callsigns of the DV Gateway (Menu 651) are another
/// list.
///
/// # Stored format
///
/// The addresses are those of PM Off; every other profile has its list
/// [`Profile::offset`] bytes further on.
///
/// | Address | Bytes | Field |
/// |---|---|---|
/// | `0x50003` | 1 | the entry in use, counted from 0 |
/// | `0x50004` | 6 × 12 | the entries: callsign (8) filled with NUL, memo (4), a [`StoredText`] |
///
/// [`Setting::DvMyCallsign`]: crate::settings::Setting::DvMyCallsign
/// [`Radio::set_dstar_callsign`]: crate::Radio::set_dstar_callsign
/// [`Radio::set_dstar_slot`]: crate::Radio::set_dstar_slot
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyCallsignList {
    /// The six entries, or the bytes of one that cannot be read.
    entries: [Result<MyCallsign, [u8; ENTRY_SIZE]>; 6],
    /// The selected entry, or the stored number if there is no such entry.
    selected: Result<DstarSlot, u8>,
}

impl MyCallsignList {
    /// Where the list of `profile` is in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        vec![region(profile)]
    }

    /// Read the list of `profile`. [`Self::unreadable`] names an entry that is no
    /// callsign with a memo.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when the list was not read from the radio.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, NotRead> {
        let [selected, stored @ ..]: [u8; 1 + 6 * ENTRY_SIZE] = memory.array(region(profile))?;
        let (stored, _none) = stored.as_chunks::<ENTRY_SIZE>();
        let mut stored = stored.iter().copied();
        let entries = [1, 2, 3, 4, 5, 6].map(|slot| {
            let bytes = stored.next().unwrap_or_default();
            MyCallsign::from_bytes(slot_of(slot), bytes).ok_or(bytes)
        });
        let slot = DstarSlot::new(selected.saturating_add(DstarSlot::MIN));
        Ok(Self {
            entries,
            selected: slot.map_err(|_out_of_range| selected),
        })
    }

    /// The entries that can be read, slot 1 first. An entry without a callsign is
    /// there too.
    pub fn iter(&self) -> impl Iterator<Item = &MyCallsign> {
        self.entries.iter().flatten()
    }

    /// The entry of `slot`, or `None` if it cannot be read.
    #[must_use]
    pub fn entry(&self, slot: DstarSlot) -> Option<&MyCallsign> {
        self.iter().find(|entry| entry.slot == slot)
    }

    /// The slot whose callsign the radio uses, or `None` if the memory names none
    /// of the six.
    #[must_use]
    pub fn selected(&self) -> Option<DstarSlot> {
        self.selected.ok()
    }

    /// What cannot be read: the entries that are no callsign with a memo, and the
    /// number of a selected entry that does not exist.
    pub fn unreadable(&self) -> impl Iterator<Item = MyCallsignError> {
        let entries = (1..).zip(&self.entries).filter_map(|(slot, entry)| {
            let bytes = *entry.as_ref().err()?;
            let slot = slot_of(slot);
            Some(MyCallsignError::Entry { slot, bytes })
        });
        let selection = self.selected.err();
        entries.chain(selection.map(|stored| MyCallsignError::Selection { stored }))
    }
}

/// One of the six own callsigns of a [`MyCallsignList`], with its memo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyCallsign {
    slot: DstarSlot,
    callsign: String,
    memo: StoredText<4>,
}

impl MyCallsign {
    /// Which of the six it is.
    #[must_use]
    pub const fn slot(&self) -> DstarSlot {
        self.slot
    }

    /// The callsign as it is stored, with its spaces. It is empty when there is
    /// none.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }

    /// The memo.
    #[must_use]
    pub const fn memo(&self) -> StoredText<4> {
        self.memo
    }

    /// Whether there is a callsign.
    #[must_use]
    pub const fn is_set(&self) -> bool {
        !self.callsign.is_empty()
    }

    /// The entry with these stored bytes, or `None` if they are none.
    fn from_bytes(slot: DstarSlot, bytes: [u8; ENTRY_SIZE]) -> Option<Self> {
        let (callsign, memo) = bytes.split_first_chunk::<8>()?;
        let callsign = StoredText::from_bytes(*callsign).ok()?.to_string();
        callsign.is_ascii().then_some(Self {
            slot,
            callsign,
            memo: StoredText::from_bytes(memo.try_into().ok()?).ok()?,
        })
    }
}

/// `MY1 N0CALL (HOME)`, or `MY1 unset`.
impl fmt::Display for MyCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            slot,
            callsign,
            memo,
        } = self;
        if callsign.is_empty() {
            write!(formatter, "{slot} unset")
        } else if memo.is_empty() {
            write!(formatter, "{slot} {callsign}")
        } else {
            write!(formatter, "{slot} {callsign} ({memo})")
        }
    }
}

/// A part of the [`MyCallsignList`] that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MyCallsignError {
    /// An entry is no callsign with a memo, but something that neither the menu of
    /// the radio nor a command stores.
    #[error("{slot} holds {bytes:02X?}, which is no callsign with a memo")]
    Entry {
        /// The slot.
        slot: DstarSlot,
        /// What is stored: the callsign (8 bytes) and the memo (4).
        bytes: [u8; 12],
    },
    /// The selected entry is none of the six.
    #[error("entry {stored} of the own callsigns, counted from 0, is selected; the last one is 5")]
    Selection {
        /// The stored number, counted from 0.
        stored: u8,
    },
}

const fn region(profile: Profile) -> Region {
    let offset = profile.offset();
    Region::const_new(REGION.start() + offset, REGION.end() + offset)
}

fn slot_of(number: u8) -> DstarSlot {
    DstarSlot::new(number).unwrap_or_else(|_| unreachable!("the slots are 1 to 6"))
}
