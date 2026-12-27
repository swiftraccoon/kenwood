//! The names and voice codes of the world regions, countries and groups.

use checked_newtype::checked_text_traits;

use super::fields::{CountryIndex, GroupIndex, RegionIndex};
use super::{REPEATER_TEXT_SIZE, RepeaterListError};
use crate::memory::{Configuration, NotRead, StoredText};
use crate::types::Region;

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;

const VOICE_CODE_SIZE: usize = 4;

const COUNTRY_VOICES: Region = Region::const_new(0x3600, 0x3858);
const GROUP_VOICES: Region = Region::const_new(0x3A00, 0x3EB0);
const REGION_NAMES: Region = Region::const_new(0x4_A000, 0x4_A060);
const COUNTRY_NAMES: Region = Region::const_new(0x4_A100, 0x4_AA60);
const GROUP_NAMES: Region = Region::const_new(0x4_AB00, 0x4_BDC0);

/// The short code of a country or a group, such as `JPN` or `JA1`: up to four
/// of the characters `A` to `Z` and `0` to `9`.
///
/// What the radio does with it is unknown. It is in the columns `Aux 1` and
/// `Aux 2` of a list file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VoiceCode([u8; VOICE_CODE_SIZE]);

checked_text_traits!(VoiceCode, RepeaterListError);

impl VoiceCode {
    /// No code.
    pub const EMPTY: Self = Self([0; VOICE_CODE_SIZE]);

    /// Check a code. An empty text is [`Self::EMPTY`].
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::InvalidVoiceCode`] for more than four
    /// characters or another one.
    pub fn new(code: &str) -> Result<Self, RepeaterListError> {
        if code.len() > VOICE_CODE_SIZE || !code.bytes().all(is_voice_byte) {
            return Err(RepeaterListError::InvalidVoiceCode {
                code: code.to_owned(),
            });
        }
        let mut bytes = [0; VOICE_CODE_SIZE];
        for (stored, byte) in bytes.iter_mut().zip(code.bytes()) {
            *stored = byte;
        }
        Ok(Self(bytes))
    }

    /// The letters and digits at the start of the stored bytes.
    fn start_of(mut bytes: [u8; VOICE_CODE_SIZE]) -> Self {
        let others = bytes.iter_mut().skip_while(|byte| is_voice_byte(**byte));
        others.for_each(|byte| *byte = 0);
        Self(bytes)
    }

    /// The code, or an empty text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&byte| byte == 0);
        let code = self.0.get(..end.unwrap_or(VOICE_CODE_SIZE));
        code.and_then(|code| std::str::from_utf8(code).ok())
            .unwrap_or_default()
    }

    /// Whether there is no code.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }
}

const fn is_voice_byte(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

/// The names of the world regions, countries and groups to which the
/// [place](super::RepeaterPlace) of a repeater leads, and the voice codes of
/// the countries and groups.
///
/// ```
/// use kenwood_tmd750::memory::repeater_list::{RepeaterNames, RepeaterPlace};
///
/// /// The group `JA1 : Kanto` of Japan.
/// fn kanto(names: &RepeaterNames) -> Option<RepeaterPlace> {
///     Some(RepeaterPlace {
///         region: names.find_region("Asia")?,
///         country: names.find_country("Japan")?,
///         group: names.find_group("JA1 : Kanto")?,
///     })
/// }
/// ```
///
/// A name or code that the radio could not have stored itself is given up to
/// its first wrong character. Its bytes are kept until it is changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterNames {
    regions: Vec<[u8; REPEATER_TEXT_SIZE]>,
    countries: Vec<[u8; REPEATER_TEXT_SIZE]>,
    groups: Vec<[u8; REPEATER_TEXT_SIZE]>,
    country_voices: Vec<[u8; VOICE_CODE_SIZE]>,
    group_voices: Vec<[u8; VOICE_CODE_SIZE]>,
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

    /// No names and no codes.
    #[must_use]
    pub fn new() -> Self {
        let [regions, countries, groups] = [
            usize::from(RegionIndex::COUNT),
            usize::from(CountryIndex::COUNT),
            usize::from(GroupIndex::COUNT),
        ];
        Self {
            regions: vec![[0; REPEATER_TEXT_SIZE]; regions],
            countries: vec![[0; REPEATER_TEXT_SIZE]; countries],
            groups: vec![[0; REPEATER_TEXT_SIZE]; groups],
            country_voices: vec![[0; VOICE_CODE_SIZE]; countries],
            group_voices: vec![[0; VOICE_CODE_SIZE]; groups],
        }
    }

    /// Read the names and codes.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when they were not read from the radio.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        Ok(Self {
            regions: read_table(memory, REGION_NAMES)?,
            countries: read_table(memory, COUNTRY_NAMES)?,
            groups: read_table(memory, GROUP_NAMES)?,
            country_voices: read_table(memory, COUNTRY_VOICES)?,
            group_voices: read_table(memory, GROUP_VOICES)?,
        })
    }

    /// Store the names and codes in place of those that `memory` holds. An
    /// unchanged one keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them; it then stays as it
    /// was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        memory.require(&Self::regions())?;
        store_table(memory, REGION_NAMES, &self.regions)?;
        store_table(memory, COUNTRY_NAMES, &self.countries)?;
        store_table(memory, GROUP_NAMES, &self.groups)?;
        store_table(memory, COUNTRY_VOICES, &self.country_voices)?;
        store_table(memory, GROUP_VOICES, &self.group_voices)
    }

    /// The name of a world region, or an empty text.
    #[must_use]
    pub fn region(&self, index: RegionIndex) -> StoredText<REPEATER_TEXT_SIZE> {
        name_in(&self.regions, index.get().into())
    }

    /// The name of a country, or an empty text.
    #[must_use]
    pub fn country(&self, index: CountryIndex) -> StoredText<REPEATER_TEXT_SIZE> {
        name_in(&self.countries, index.get().into())
    }

    /// The name of a group, or an empty text.
    #[must_use]
    pub fn group(&self, index: GroupIndex) -> StoredText<REPEATER_TEXT_SIZE> {
        name_in(&self.groups, index.get().into())
    }

    /// The first world region with this name.
    #[must_use]
    pub fn find_region(&self, name: &str) -> Option<RegionIndex> {
        (0..RegionIndex::COUNT)
            .filter_map(|index| RegionIndex::new(index).ok())
            .find(|index| is_named(self.region(*index), name))
    }

    /// The first country with this name.
    #[must_use]
    pub fn find_country(&self, name: &str) -> Option<CountryIndex> {
        (0..CountryIndex::COUNT)
            .filter_map(|index| CountryIndex::new(index).ok())
            .find(|index| is_named(self.country(*index), name))
    }

    /// The first group with this name.
    #[must_use]
    pub fn find_group(&self, name: &str) -> Option<GroupIndex> {
        (0..GroupIndex::COUNT)
            .filter_map(|index| GroupIndex::new(index).ok())
            .find(|index| is_named(self.group(*index), name))
    }

    /// Change the name of a world region.
    pub fn set_region(&mut self, index: RegionIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.regions, index.get().into(), name);
    }

    /// Change the name of a country.
    pub fn set_country(&mut self, index: CountryIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.countries, index.get().into(), name);
    }

    /// Change the name of a group.
    pub fn set_group(&mut self, index: GroupIndex, name: StoredText<REPEATER_TEXT_SIZE>) {
        rename(&mut self.groups, index.get().into(), name);
    }

    /// The voice code of a country.
    #[must_use]
    pub fn country_voice(&self, index: CountryIndex) -> VoiceCode {
        voice_in(&self.country_voices, index.get().into())
    }

    /// The voice code of a group.
    #[must_use]
    pub fn group_voice(&self, index: GroupIndex) -> VoiceCode {
        voice_in(&self.group_voices, index.get().into())
    }

    /// Change the voice code of a country.
    pub fn set_country_voice(&mut self, index: CountryIndex, code: VoiceCode) {
        recode(&mut self.country_voices, index.get().into(), code);
    }

    /// Change the voice code of a group.
    pub fn set_group_voice(&mut self, index: GroupIndex, code: VoiceCode) {
        recode(&mut self.group_voices, index.get().into(), code);
    }
}

impl Default for RepeaterNames {
    fn default() -> Self {
        Self::new()
    }
}

fn read_table<const N: usize>(
    memory: &Configuration,
    table: Region,
) -> Result<Vec<[u8; N]>, NotRead> {
    let (stored, _none) = memory.bytes(table)?.as_chunks();
    Ok(stored.to_vec())
}

fn store_table<const N: usize>(
    memory: &mut Configuration,
    table: Region,
    fields: &[[u8; N]],
) -> Result<(), NotRead> {
    let (stored, _none) = memory.bytes_mut(table)?.as_chunks_mut();
    for (stored, field) in stored.iter_mut().zip(fields) {
        *stored = *field;
    }
    Ok(())
}

/// A stored name. Erased bytes are none.
fn name_in(names: &[[u8; REPEATER_TEXT_SIZE]], index: usize) -> StoredText<REPEATER_TEXT_SIZE> {
    let stored = names.get(index);
    let written = stored.filter(|name| **name != [0xFF; REPEATER_TEXT_SIZE]);
    written.map_or(StoredText::EMPTY, |name| StoredText::start_of(*name))
}

fn is_named(stored: StoredText<REPEATER_TEXT_SIZE>, name: &str) -> bool {
    !stored.is_empty() && StoredText::new(name).is_ok_and(|name| name == stored)
}

fn rename(
    names: &mut [[u8; REPEATER_TEXT_SIZE]],
    index: usize,
    name: StoredText<REPEATER_TEXT_SIZE>,
) {
    if let Some(stored) = names.get_mut(index) {
        *stored = *name.as_bytes();
    }
}

fn voice_in(voices: &[[u8; VOICE_CODE_SIZE]], index: usize) -> VoiceCode {
    let stored = voices.get(index);
    stored.map_or(VoiceCode::EMPTY, |code| VoiceCode::start_of(*code))
}

fn recode(voices: &mut [[u8; VOICE_CODE_SIZE]], index: usize, code: VoiceCode) {
    if let Some(stored) = voices.get_mut(index) {
        *stored = code.0;
    }
}
