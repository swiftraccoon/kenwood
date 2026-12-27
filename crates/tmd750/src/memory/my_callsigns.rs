//! The own callsigns for D-STAR of one profile.

use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::{DstarCallsignEntry, DstarCallsignText, DstarSlot, Profile, Region};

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
const CALLSIGN_SIZE: usize = DstarCallsignEntry::MAX_CALLSIGN_LEN;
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
///         let in_use = list.selected() == Some(entry.slot);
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
/// | `0x50004` | 6 × 12 | the entries: callsign (8), memo (4), each filled with NUL |
///
/// [`Setting::DvMyCallsign`]: crate::settings::Setting::DvMyCallsign
/// [`Radio::set_dstar_callsign`]: crate::Radio::set_dstar_callsign
/// [`Radio::set_dstar_slot`]: crate::Radio::set_dstar_slot
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyCallsignList {
    entries: [Result<DstarCallsignEntry, ValidationError>; 6],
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
        let [selected, entries @ ..] = memory.bytes(region(profile))? else {
            unreachable!("the region has bytes")
        };
        let mut list = Self {
            entries: [1, 2, 3, 4, 5, 6].map(|slot| Ok(DstarCallsignEntry::empty(slot_of(slot)))),
            selected: DstarSlot::new(selected.saturating_add(DstarSlot::MIN))
                .map_err(|_out_of_range| *selected),
        };
        let (stored, _none) = entries.as_chunks::<ENTRY_SIZE>();
        for ((slot, entry), stored) in (1..).zip(&mut list.entries).zip(stored) {
            *entry = stored_entry(slot_of(slot), stored);
        }
        Ok(list)
    }

    /// The entries that can be read, slot 1 first. An entry without a callsign is
    /// there too.
    pub fn iter(&self) -> impl Iterator<Item = &DstarCallsignEntry> {
        self.entries.iter().flatten()
    }

    /// The entry of `slot`, or `None` if it cannot be read.
    #[must_use]
    pub fn entry(&self, slot: DstarSlot) -> Option<&DstarCallsignEntry> {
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
            let source = entry.as_ref().err()?.clone();
            let slot = slot_of(slot);
            Some(MyCallsignError::Entry { slot, source })
        });
        let selection = self.selected.err();
        entries.chain(selection.map(|stored| MyCallsignError::Selection { stored }))
    }
}

/// A part of the [`MyCallsignList`] that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MyCallsignError {
    /// An entry holds bytes that no command could have stored.
    #[error("{slot}: {source}")]
    Entry {
        /// The slot.
        slot: DstarSlot,
        /// What is wrong with it.
        #[source]
        source: ValidationError,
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

fn stored_entry(
    slot: DstarSlot,
    stored: &[u8; ENTRY_SIZE],
) -> Result<DstarCallsignEntry, ValidationError> {
    let (callsign, memo) = stored.split_at(CALLSIGN_SIZE);
    let text = DstarCallsignText {
        callsign: padded_text(callsign)?.into(),
        memo: padded_text(memo)?.into(),
    };
    DstarCallsignEntry::new(slot, text)
}

/// The text of a field that is filled with NUL.
fn padded_text(field: &[u8]) -> Result<&str, ValidationError> {
    let length = field
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(field.len());
    let (text, padding) = field.split_at(length);
    if padding.iter().any(|&byte| byte != 0) || !text.is_ascii() {
        return Err(ValidationError::InvalidCallsignText {
            text: String::from_utf8_lossy(field).into_owned(),
        });
    }
    std::str::from_utf8(text).map_err(|_| ValidationError::InvalidCallsignText {
        text: String::from_utf8_lossy(field).into_owned(),
    })
}
