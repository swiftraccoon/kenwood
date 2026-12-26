//! The memory groups.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::Channels;
use crate::error::{SettingName, ValidationError};
use crate::types::ChannelName;

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;

/// How many memory groups there are.
pub const MEMORY_GROUPS: u8 = 30;

/// The slot with the name of group 0.
const FIRST_SLOT: u16 = 1152;
/// The slot with the name of the group of the weather channels.
const WEATHER_SLOT: u16 = 1182;

/// One of the groups for the memory channels 000 to 999, `0` to `29`.
///
/// A new radio names them `GRP-0` to `GRP-29`, and shows the name when a group
/// is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryGroup(u8);

checked_integer_traits!(MemoryGroup, u8, index, ValidationError);

impl MemoryGroup {
    /// The group with this number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above 29.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index >= MEMORY_GROUPS {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::MemoryGroup,
                value: index as u64,
                max: (MEMORY_GROUPS - 1) as u64,
            })
        } else {
            Ok(Self(index))
        }
    }

    /// The number.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }

    /// All of them, in order.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..MEMORY_GROUPS).map(Self)
    }

    /// The slot with its name.
    const fn slot(self) -> u16 {
        FIRST_SLOT + self.0 as u16
    }
}

impl fmt::Display for MemoryGroup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "group {}", self.0)
    }
}

impl Channels {
    /// The name of a memory group.
    #[must_use]
    pub fn group_name(&self, group: MemoryGroup) -> ChannelName {
        self.name(group.slot())
    }

    /// Every memory group with its name.
    pub fn group_names(&self) -> impl Iterator<Item = (MemoryGroup, ChannelName)> {
        MemoryGroup::all().map(|group| (group, self.group_name(group)))
    }

    /// The name of the group of the weather channels, `Weather` in a new radio.
    #[must_use]
    pub fn weather_group_name(&self) -> ChannelName {
        self.name(WEATHER_SLOT)
    }

    /// Name a memory group (Menu 201). With [`ChannelName::EMPTY`] it gets back
    /// the name of a new radio, `GRP-3` for group 3.
    ///
    /// ```
    /// use kenwood_tmd750::memory::{Channels, MemoryGroup};
    ///
    /// fn name_a_group(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
    ///     channels.set_group_name(MemoryGroup::new(3)?, "Repeaters".parse()?);
    ///     Ok(())
    /// }
    /// ```
    pub fn set_group_name(&mut self, group: MemoryGroup, name: ChannelName) {
        self.put_name(group.slot(), or_default(name, &format!("GRP-{}", group.0)));
    }

    /// Name the group of the weather channels. With [`ChannelName::EMPTY`] it gets
    /// back the name of a new radio, `Weather`.
    pub fn set_weather_group_name(&mut self, name: ChannelName) {
        self.put_name(WEATHER_SLOT, or_default(name, "Weather"));
    }
}

/// `name`, or the name of a new radio in place of an empty one.
fn or_default(name: ChannelName, default: &str) -> ChannelName {
    if name.is_empty() {
        ChannelName::new(default).unwrap_or_else(|_| unreachable!("a short ASCII name"))
    } else {
        name
    }
}
