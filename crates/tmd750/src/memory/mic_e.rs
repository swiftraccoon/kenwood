//! The codes by which the station list names the radio of an APRS station.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::mic_e::{MicEFamily, MicETypeCode, MicETypeCodeTables};
//!
//! fn name_a_model(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut tables = MicETypeCodeTables::read(memory)?;
//!     tables.set(MicEFamily::Yaesu, 0, MicETypeCode::new('z', "FT-99")?)?;
//!     tables.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! The text of a position in the Mic-E format can have a code for the model of
//! the radio around it. The station list shows the name that belongs to the
//! code, and the text without the code. These tables add up to five codes for
//! each of three families of radios. An entry applies to a text of this form:
//!
//! | Family | First character | At the end |
//! |---|---|---|
//! | Kenwood's handheld radios | `>` | the code |
//! | Kenwood's mobile radios | `]` | the code |
//! | Yaesu's radios | a grave accent | `_` and the code |
//!
//! The codes that the firmware knows itself come first: an entry with the code
//! `^` of the TH-D74 among the handheld radios has no effect.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x800` | 5 × 16 | Kenwood's handheld radios |
//! | `0x850` | 5 × 16 | Kenwood's mobile radios |
//! | `0x8A0` | 5 × 16 | Yaesu's radios |
//!
//! An entry:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 1 | the code, an ASCII character from `!` to `~` |
//! | 1 | 15 | the name of the model in ASCII, filled with NUL |
//!
//! An entry is unused when all of its bytes are zero. They are all `0xFF` in
//! tables that were never written, and such an entry is unused too.

use std::fmt;

use super::{Configuration, NotRead};
use crate::types::Region;

#[cfg(test)]
#[path = "mic_e_tests.rs"]
mod tests;

/// The entries of each table.
pub const MIC_E_TABLE_ENTRIES: usize = 5;
/// The bytes of a stored entry.
pub const MIC_E_ENTRY_SIZE: usize = 16;
/// The characters that the name of a model can have.
pub const MIC_E_MODEL_SIZE: usize = 15;

/// The three tables, one after the other.
const TABLES: Region = Region::const_new(0x800, 0x8F0);

/// An entry as the memory has it.
type StoredEntry = [u8; MIC_E_ENTRY_SIZE];

/// The radios that a table is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MicEFamily {
    /// Kenwood's handheld radios.
    KenwoodHandheld,
    /// Kenwood's mobile radios.
    KenwoodMobile,
    /// Yaesu's radios.
    Yaesu,
}

impl MicEFamily {
    /// All of them, in the order of their tables.
    pub const ALL: [Self; 3] = [Self::KenwoodHandheld, Self::KenwoodMobile, Self::Yaesu];
}

impl fmt::Display for MicEFamily {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::KenwoodHandheld => "Kenwood handheld",
            Self::KenwoodMobile => "Kenwood mobile",
            Self::Yaesu => "Yaesu",
        })
    }
}

/// A code and the name of the model that it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MicETypeCode {
    code: u8,
    model: [u8; MIC_E_MODEL_SIZE],
}

impl MicETypeCode {
    /// The code of the radio with this name.
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::InvalidCode`] for a character that is not
    /// one of `!` to `~`, and [`MicETypeCodeError::InvalidModel`] for a name of
    /// more than 15 characters or with a character that is neither a space nor
    /// one of `!` to `~`.
    pub fn new(code: char, model: &str) -> Result<Self, MicETypeCodeError> {
        let code = u8::try_from(code)
            .ok()
            .filter(u8::is_ascii_graphic)
            .ok_or(MicETypeCodeError::InvalidCode { code })?;
        if model.len() > MIC_E_MODEL_SIZE || !model.bytes().all(is_model_byte) {
            return Err(MicETypeCodeError::InvalidModel {
                model: model.to_owned(),
            });
        }
        let mut field = [0; MIC_E_MODEL_SIZE];
        for (destination, source) in field.iter_mut().zip(model.bytes()) {
            *destination = source;
        }
        Ok(Self { code, model: field })
    }

    /// The code that a stored entry holds, or `None` for an unused entry.
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::Malformed`] for a code or a name that
    /// [`Self::new`] refuses, and for a name with something after its first
    /// NUL.
    pub fn from_bytes(bytes: [u8; MIC_E_ENTRY_SIZE]) -> Result<Option<Self>, MicETypeCodeError> {
        if is_unused(&bytes) {
            return Ok(None);
        }
        let [code, model @ ..] = bytes;
        let length = model
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(MIC_E_MODEL_SIZE);
        let (text, padding) = model.split_at(length);
        if !code.is_ascii_graphic()
            || !text.iter().copied().all(is_model_byte)
            || padding.iter().any(|&byte| byte != 0)
        {
            return Err(MicETypeCodeError::Malformed { bytes });
        }
        Ok(Some(Self { code, model }))
    }

    /// The bytes that store it.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; MIC_E_ENTRY_SIZE] {
        let mut bytes = [0; MIC_E_ENTRY_SIZE];
        for (destination, source) in bytes
            .iter_mut()
            .zip(std::iter::once(self.code).chain(self.model))
        {
            *destination = source;
        }
        bytes
    }

    /// The code.
    #[must_use]
    pub const fn code(&self) -> char {
        self.code as char
    }

    /// The name of the model.
    #[must_use]
    pub fn model(&self) -> &str {
        let length = self
            .model
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(MIC_E_MODEL_SIZE);
        self.model
            .get(..length)
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }
}

impl fmt::Display for MicETypeCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {:?}", self.code(), self.model())
    }
}

const fn is_model_byte(byte: u8) -> bool {
    matches!(byte, b' '..=b'~')
}

/// Whether a stored entry is unused.
fn is_unused(entry: &StoredEntry) -> bool {
    [[0; MIC_E_ENTRY_SIZE], [0xFF; MIC_E_ENTRY_SIZE]].contains(entry)
}

/// The tables of the three families. The default has no entry in any of them.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct MicETypeCodeTables {
    kenwood_handheld: [StoredEntry; MIC_E_TABLE_ENTRIES],
    kenwood_mobile: [StoredEntry; MIC_E_TABLE_ENTRIES],
    yaesu: [StoredEntry; MIC_E_TABLE_ENTRIES],
}

impl MicETypeCodeTables {
    /// Where the tables are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![TABLES]
    }

    /// Read the tables. An entry that cannot be read is in [`Self::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, MicETypeCodeError> {
        let (entries, _none) = memory.bytes(TABLES)?.as_chunks();
        let (stored, _none) = entries.as_chunks();
        let mut tables = Self::default();
        for (family, stored) in MicEFamily::ALL.into_iter().zip(stored) {
            *tables.stored_mut(family) = *stored;
        }
        Ok(tables)
    }

    /// The table of `family`, with `None` for an entry that is unused or cannot be
    /// read.
    #[must_use]
    pub fn table(&self, family: MicEFamily) -> [Option<MicETypeCode>; MIC_E_TABLE_ENTRIES] {
        self.stored(family)
            .map(|entry| MicETypeCode::from_bytes(entry).ok().flatten())
    }

    /// The entry at `position` in the table of `family`, counted from 0, or
    /// `None` for one that is unused or cannot be read.
    #[must_use]
    pub fn get(&self, family: MicEFamily, position: usize) -> Option<MicETypeCode> {
        self.table(family).get(position).copied().flatten()
    }

    /// The entries that cannot be read, each as a [`MicETypeCodeError::Entry`].
    /// [`Self::store`] keeps their bytes.
    pub fn unreadable(&self) -> impl Iterator<Item = MicETypeCodeError> {
        MicEFamily::ALL.into_iter().flat_map(|family| {
            let entries = self.stored(family).iter().enumerate();
            entries.filter_map(move |(position, &entry)| {
                let source = Box::new(MicETypeCode::from_bytes(entry).err()?);
                Some(MicETypeCodeError::Entry {
                    family,
                    position,
                    source,
                })
            })
        })
    }

    /// Put `code` at `position` in the table of `family`, in place of the entry
    /// that is there.
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::PositionOutOfRange`] past the fifth entry.
    pub fn set(
        &mut self,
        family: MicEFamily,
        position: usize,
        code: MicETypeCode,
    ) -> Result<(), MicETypeCodeError> {
        *self.entry(family, position)? = code.to_bytes();
        Ok(())
    }

    /// Take the entry at `position` out of the table of `family`.
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::PositionOutOfRange`] past the fifth entry.
    pub fn clear(&mut self, family: MicEFamily, position: usize) -> Result<(), MicETypeCodeError> {
        let entry = self.entry(family, position)?;
        if !is_unused(entry) {
            *entry = [0; MIC_E_ENTRY_SIZE];
        }
        Ok(())
    }

    /// Store the tables. An entry that was not changed keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`MicETypeCodeError::NotRead`] when `memory` does not hold them;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), MicETypeCodeError> {
        let (stored, _none) = memory.bytes_mut(TABLES)?.as_chunks_mut();
        let entries = MicEFamily::ALL.map(|family| self.stored(family));
        for (stored, entry) in stored.iter_mut().zip(entries.into_iter().flatten()) {
            *stored = *entry;
        }
        Ok(())
    }

    const fn stored(&self, family: MicEFamily) -> &[StoredEntry; MIC_E_TABLE_ENTRIES] {
        match family {
            MicEFamily::KenwoodHandheld => &self.kenwood_handheld,
            MicEFamily::KenwoodMobile => &self.kenwood_mobile,
            MicEFamily::Yaesu => &self.yaesu,
        }
    }

    const fn stored_mut(&mut self, family: MicEFamily) -> &mut [StoredEntry; MIC_E_TABLE_ENTRIES] {
        match family {
            MicEFamily::KenwoodHandheld => &mut self.kenwood_handheld,
            MicEFamily::KenwoodMobile => &mut self.kenwood_mobile,
            MicEFamily::Yaesu => &mut self.yaesu,
        }
    }

    fn entry(
        &mut self,
        family: MicEFamily,
        position: usize,
    ) -> Result<&mut StoredEntry, MicETypeCodeError> {
        self.stored_mut(family)
            .get_mut(position)
            .ok_or(MicETypeCodeError::PositionOutOfRange { position })
    }
}

impl fmt::Debug for MicETypeCodeTables {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tables = MicEFamily::ALL.map(|family| (family, self.table(family)));
        formatter.debug_map().entries(tables).finish()
    }
}

/// Why the tables cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MicETypeCodeError {
    /// The tables were not read from the radio.
    #[error("the Mic-E type codes were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A code is not one of the characters `!` to `~`.
    #[error("Mic-E type code {code:?} is not one printable ASCII character other than space")]
    InvalidCode {
        /// The code.
        code: char,
    },
    /// A name has more than 15 characters, or one that is not printable ASCII.
    #[error(
        "model name {model:?} is longer than 15 bytes or holds a character outside printable ASCII"
    )]
    InvalidModel {
        /// The name.
        model: String,
    },
    /// A stored entry is not a code and a name, filled with NUL.
    #[error("stored Mic-E type code entry {bytes:02X?} is not a zero-filled code and model name")]
    Malformed {
        /// Its bytes.
        bytes: [u8; MIC_E_ENTRY_SIZE],
    },
    /// A table has [`MIC_E_TABLE_ENTRIES`] entries.
    #[error("Mic-E table position {position} is outside 0..5")]
    PositionOutOfRange {
        /// The position that was asked for.
        position: usize,
    },
    /// A stored entry cannot be read.
    #[error("{family} Mic-E entry {position}: {source}")]
    Entry {
        /// The table.
        family: MicEFamily,
        /// The position in it, counted from 0.
        position: usize,
        /// What is wrong with it.
        source: Box<Self>,
    },
}
