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
/// The settings from [`Setting::DvMyCallsign`] on hold the same, and
/// [`Radio::set_dstar_callsign`] and [`Radio::set_dstar_slot`] change them
/// without programming mode. The callsigns of the DV Gateway (Menu 651) are
/// another list.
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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MyCallsignList {
    entries: [DstarCallsignEntry; 6],
    selected: DstarSlot,
}

impl MyCallsignList {
    /// Where the list of `profile` is in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        vec![region(profile)]
    }

    /// Read the list of `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`MyCallsignError::NotRead`] when the list was not read,
    /// [`MyCallsignError::Entry`] for an entry that no command could have
    /// stored, and [`MyCallsignError::Selection`] when none of the six is
    /// selected.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, MyCallsignError> {
        let [stored, entries @ ..] = memory.bytes(region(profile))? else {
            unreachable!("the region has bytes")
        };
        let selected = DstarSlot::new(stored.saturating_add(DstarSlot::MIN))
            .map_err(|_| MyCallsignError::Selection { stored: *stored })?;
        let mut list = Self {
            entries: [1, 2, 3, 4, 5, 6].map(|slot| DstarCallsignEntry::empty(slot_of(slot))),
            selected,
        };
        let (stored, _none) = entries.as_chunks::<ENTRY_SIZE>();
        for (entry, stored) in list.entries.iter_mut().zip(stored) {
            let (callsign, memo) = stored.split_at(CALLSIGN_SIZE);
            let slot = entry.slot;
            *entry = padded_text(callsign)
                .and_then(|callsign| {
                    let memo = padded_text(memo)?;
                    DstarCallsignEntry::new(
                        slot,
                        DstarCallsignText {
                            callsign: callsign.into(),
                            memo: memo.into(),
                        },
                    )
                })
                .map_err(|source| MyCallsignError::Entry { slot, source })?;
        }
        Ok(list)
    }

    /// The six entries, slot 1 first.
    #[must_use]
    pub const fn entries(&self) -> &[DstarCallsignEntry; 6] {
        &self.entries
    }

    /// The entry of `slot`.
    #[must_use]
    pub const fn entry(&self, slot: DstarSlot) -> &DstarCallsignEntry {
        let [one, two, three, four, five, six] = &self.entries;
        match slot.as_raw() {
            1 => one,
            2 => two,
            3 => three,
            4 => four,
            5 => five,
            _ => six,
        }
    }

    /// The slot whose callsign the radio uses.
    #[must_use]
    pub const fn selected(&self) -> DstarSlot {
        self.selected
    }
}

/// Why the own callsigns cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MyCallsignError {
    /// The list was not read from the radio.
    #[error("the own callsigns were not read: {0}")]
    NotRead(#[from] NotRead),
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
