//! Differences between two images of the memory, a search for channels, and
//! menu settings from a backup.
//!
//! | Method | Finds |
//! |---|---|
//! | [`MemoryImage::menu_changes`] | menu settings with another value |
//! | [`MemoryImage::channel_changes`] | channels that were added, removed or changed |
//! | [`MemoryImage::group_name_changes`] | groups with another name |
//! | [`MemoryImage::page_changes`] | every page that differs, also outside of menus and channels |
//! | [`MemoryImage::backup_delta`] | how many there are of all these |
//! | [`ChannelAccess::search`] | channels by name, group, mode or frequency |
//! | [`ChannelAccess::duplicate_groups`] | channels with the same frequency and mode |
//!
//! This prints what changed between two backups:
//!
//! ```rust,no_run
//! use kenwood_thd75::MemoryImage;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let old = MemoryImage::open("old.d75")?;
//! let new = MemoryImage::open("new.d75")?;
//! for change in old.menu_changes(&new)? {
//!     println!("{}: {:?}", change.field().descriptor.name, change.after());
//! }
//! for change in old.channel_changes(&new)? {
//!     println!("channel {}: {}", change.after().number(), change.after().name());
//! }
//! # Ok(())
//! # }
//! ```
//!
//! [`MenuRestore`] writes menu settings of a backup to a radio. For channels
//! and names of groups, use [`ChannelPlan::restore`] and
//! [`ChannelPlan::restore_groups`].
//!
//! [`ChannelPlan::restore`]: super::channel_plan::ChannelPlan::restore
//! [`ChannelPlan::restore_groups`]: super::channel_plan::ChannelPlan::restore_groups

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use kenwood_schema::DecodedFieldValue;
use kenwood_transport::Transport;

use super::{
    ChannelAccess, ChannelEntry, MCP_D75_MENU_FIELDS, MemoryError, MemoryImage, MenuField,
    PatchPlanner, PatchSet, SchemaError, menu_field,
};
use crate::error::ValidationError;
use crate::protocol::programming::PAGE_SIZE;
use crate::radio::menu::MenuFieldSnapshot;
use crate::types::{ChannelDisplayName, ChannelMode, Frequency, MemoryGroup};
use crate::{Error, McpPage, Radio, WritableMcpPage};

/// A menu setting with two different values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuChange {
    field: &'static MenuField,
    before: DecodedFieldValue,
    after: DecodedFieldValue,
}

impl MenuChange {
    /// The setting, with its name and the names of its values.
    #[must_use]
    pub const fn field(&self) -> &'static MenuField {
        self.field
    }

    /// The value in the first image, or in the radio before a [`MenuRestore`].
    #[must_use]
    pub const fn before(&self) -> &DecodedFieldValue {
        &self.before
    }

    /// The value in the second image, or in the backup of a [`MenuRestore`].
    #[must_use]
    pub const fn after(&self) -> &DecodedFieldValue {
        &self.after
    }
}

/// A channel before and after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelChange {
    before: ChannelEntry,
    after: ChannelEntry,
}

impl ChannelChange {
    /// Both entries must have the same number.
    pub(super) const fn new(before: ChannelEntry, after: ChannelEntry) -> Self {
        Self { before, after }
    }

    /// The channel before the change. It is empty if the change adds the channel.
    #[must_use]
    pub const fn before(&self) -> &ChannelEntry {
        &self.before
    }

    /// The channel after the change. It is empty if the change removes the channel.
    #[must_use]
    pub const fn after(&self) -> &ChannelEntry {
        &self.after
    }
}

/// A group before and after its name changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupNameChange {
    /// The group.
    pub group: MemoryGroup,
    /// Its old name.
    pub before: ChannelDisplayName,
    /// Its new name, which is empty if the name was removed.
    pub after: ChannelDisplayName,
}

/// A page of 256 bytes that differs between two images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageChange {
    page: McpPage,
    first_offset: usize,
    count: usize,
}

impl PageChange {
    /// The page. It may be one of the factory calibration.
    #[must_use]
    pub const fn page(self) -> McpPage {
        self.page
    }

    /// Address of the first byte that differs. In a `.d75` file it stands 256 bytes
    /// further on.
    #[must_use]
    pub const fn first_offset(self) -> usize {
        self.first_offset
    }

    /// How many of its bytes differ, 1 to 256.
    #[must_use]
    pub const fn changed_bytes(self) -> usize {
        self.count
    }
}

/// How much differs between two images.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BackupDelta {
    /// Channels that only the second image has.
    pub added: usize,
    /// Channels that only the first image has.
    pub removed: usize,
    /// Channels that both have, with a difference.
    pub edited: usize,
    /// Groups with another name.
    pub group_names: usize,
    /// Pages that differ, for whatever reason.
    pub pages: usize,
}

impl MemoryImage {
    /// Compares all bytes and returns the pages that differ, in ascending order.
    ///
    /// These can also be the VFO, unused records and the factory calibration. To
    /// write a change to a radio, use [`MenuRestore`] or a
    /// [`ChannelPlan`](super::channel_plan::ChannelPlan), not whole pages of
    /// another image.
    pub fn page_changes<'a>(&'a self, later: &'a Self) -> impl Iterator<Item = PageChange> + 'a {
        let (before, _) = self.as_raw().as_chunks::<PAGE_SIZE>();
        let (after, _) = later.as_raw().as_chunks::<PAGE_SIZE>();
        McpPage::all()
            .zip(before.iter().zip(after))
            .filter_map(|(page, (a, b))| {
                if a == b {
                    return None;
                }
                let mut differences = a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b);
                let (first, _) = differences.next()?;
                Some(PageChange {
                    page,
                    first_offset: usize::from(page.as_raw()) * PAGE_SIZE + first,
                    count: 1 + differences.count(),
                })
            })
    }

    /// Counts the differences to a later image. A channel that moved to an empty
    /// number counts as removed and as added.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] if a channel or the name of a group is malformed.
    pub fn backup_delta(&self, later: &Self) -> Result<BackupDelta, MemoryError> {
        let mut delta = BackupDelta {
            group_names: self.group_name_changes(later)?.len(),
            pages: self.page_changes(later).count(),
            ..BackupDelta::default()
        };
        for change in self.channel_changes(later)? {
            if !change.before().is_programmed() {
                delta.added += 1;
            } else if !change.after().is_programmed() {
                delta.removed += 1;
            } else {
                delta.edited += 1;
            }
        }
        Ok(delta)
    }

    /// The menu settings with another value in `other`, in the order of
    /// [`MCP_D75_MENU_FIELDS`]. Numbers that the menu does not offer count too.
    ///
    /// # Errors
    ///
    /// [`SchemaError`] if a setting that differs is malformed in one of the images.
    pub fn menu_changes(&self, other: &Self) -> Result<Vec<MenuChange>, SchemaError> {
        let mut changes = Vec::new();
        for field in MCP_D75_MENU_FIELDS {
            let descriptor = field.descriptor;
            let len = descriptor.codec.encoded_len();
            if let Some(bytes) = self.read_region(descriptor.offset, len)
                && Some(bytes) == other.read_region(descriptor.offset, len)
            {
                continue;
            }
            let before = field.read_stored(self.as_raw())?;
            let after = field.read_stored(other.as_raw())?;
            if before != after {
                changes.push(MenuChange {
                    field,
                    before,
                    after,
                });
            }
        }
        Ok(changes)
    }

    /// The channels that differ in `other`, by number: in a setting, the name, the
    /// group, the scan lockout or an unknown bit. Two empty channels never differ.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a channel is malformed in one of the images.
    pub fn channel_changes(&self, other: &Self) -> Result<Vec<ChannelChange>, MemoryError> {
        let original = self.channels();
        let replacement = other.channels();
        let mut changes = Vec::new();
        for number in crate::RegularChannel::all() {
            let before = original.get(number)?;
            let after = replacement.get(number)?;
            if (before.is_programmed() || after.is_programmed()) && before != after {
                changes.push(ChannelChange::new(before, after));
            }
        }
        Ok(changes)
    }

    /// The groups with another name in `other`, by number.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a name is malformed in one of the images.
    pub fn group_name_changes(&self, other: &Self) -> Result<Vec<GroupNameChange>, MemoryError> {
        let original = self.channels();
        let replacement = other.channels();
        let mut changes = Vec::new();
        for group in MemoryGroup::all() {
            let before = original.group_name(group)?;
            let after = replacement.group_name(group)?;
            if before != after {
                changes.push(GroupNameChange {
                    group,
                    before,
                    after,
                });
            }
        }
        Ok(changes)
    }
}

/// An order of channels. Channels that are equal in it stay in the order of
/// their numbers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ChannelOrder {
    /// By number.
    #[default]
    Number,
    /// By receive frequency.
    Frequency,
    /// By name, as ASCII orders it: digits, capital letters, small letters.
    Name,
    /// By group.
    Group,
}

impl FromStr for ChannelOrder {
    type Err = ValidationError;

    /// Reads `number`, `frequency`, `name` or `group`, in upper or lower case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [
            ("number", Self::Number),
            ("frequency", Self::Frequency),
            ("name", Self::Name),
            ("group", Self::Group),
        ]
        .into_iter()
        .find_map(|(word, order)| text.eq_ignore_ascii_case(word).then_some(order))
        .ok_or_else(|| ValidationError::InvalidTextValue {
            name: "channel order",
            value: text.to_owned(),
            detail: "must be number, frequency, name or group",
            reason: "unrecognized word".to_owned(),
        })
    }
}

/// Which channels [`ChannelAccess::search`] returns, and in which order. A
/// channel must meet every condition that is set; the default returns all
/// channels in use.
///
/// ```rust,no_run
/// use kenwood_thd75::memory::backup::{ChannelOrder, ChannelQuery};
/// use kenwood_thd75::{MemoryImage, types::ChannelMode};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let query = ChannelQuery {
///     mode: Some(ChannelMode::Fm),
///     order: ChannelOrder::Frequency,
///     ..ChannelQuery::default()
/// };
/// for channel in MemoryImage::open("radio.d75")?.channels().search(&query)? {
///     println!("{} {}", channel.number(), channel.name());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ChannelQuery {
    /// Text that stands somewhere in the name, in upper or lower case. Spaces
    /// count.
    pub name_contains: Option<ChannelDisplayName>,
    /// Group of the channel.
    pub group: Option<MemoryGroup>,
    /// Mode of the channel.
    pub mode: Option<ChannelMode>,
    /// Receive frequency of the channel.
    pub frequency: Option<Frequency>,
    /// Only channels whose receive frequency and mode another channel of the result
    /// has too. Their tones, offsets, names and groups may differ.
    pub duplicates_only: bool,
    /// Order of the result.
    pub order: ChannelOrder,
}

impl ChannelAccess<'_> {
    /// The channels in use that a query describes.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if any channel is malformed, even one that the
    /// query leaves out.
    pub fn search(&self, query: &ChannelQuery) -> Result<Vec<ChannelEntry>, MemoryError> {
        let mut entries = self.all()?;
        let pattern = query
            .name_contains
            .as_ref()
            .map(|name| name.as_str().to_ascii_lowercase());
        entries.retain(|entry| {
            entry.programmed().is_some_and(|record| {
                query
                    .group
                    .is_none_or(|group| entry.flag().group() == Some(group))
                    && query.mode.is_none_or(|mode| record.mode == mode)
                    && query
                        .frequency
                        .is_none_or(|frequency| record.receive_frequency == frequency)
                    && pattern.as_ref().is_none_or(|text| {
                        entry.name().as_str().to_ascii_lowercase().contains(text)
                    })
            })
        });
        if query.duplicates_only {
            let mut counts = HashMap::new();
            for channel in &entries {
                *counts.entry(channel.duplicate_key()).or_insert(0_usize) += 1;
            }
            entries.retain(|entry| {
                counts
                    .get(&entry.duplicate_key())
                    .is_some_and(|count| *count > 1)
            });
        }
        query.order.sort(&mut entries);
        Ok(entries)
    }

    /// The channels that share receive frequency and mode with another one, one
    /// list for each such pair.
    ///
    /// Their tones, offsets and names may differ, so look at them before you remove
    /// some with
    /// [`ChannelPlan::resolve_duplicates`](super::channel_plan::ChannelPlan::resolve_duplicates).
    /// A list is in the order of the numbers, and so are the lists by their first
    /// channel.
    ///
    /// # Errors
    ///
    /// [`MemoryError`] if a channel is malformed.
    pub fn duplicate_groups(&self) -> Result<Vec<Vec<ChannelEntry>>, MemoryError> {
        let mut groups = HashMap::new();
        for entry in self.all()? {
            if let Some(key) = entry.duplicate_key() {
                groups.entry(key).or_insert_with(Vec::new).push(entry);
            }
        }
        let mut duplicates: Vec<_> = groups
            .into_values()
            .filter(|group| group.len() > 1)
            .collect();
        duplicates.sort_unstable_by_key(|group| group.first().map(ChannelEntry::number));
        Ok(duplicates)
    }
}

impl ChannelOrder {
    /// Sorts entries that are in the order of their numbers.
    pub(super) fn sort(self, entries: &mut [ChannelEntry]) {
        match self {
            Self::Number => {}
            Self::Frequency => {
                entries.sort_by_key(|entry| entry.programmed().map(|c| c.receive_frequency));
            }
            Self::Name => entries.sort_by(|a, b| a.name().cmp(b.name())),
            Self::Group => entries.sort_by_key(|entry| entry.flag().group()),
        }
    }
}

/// Why menu settings of a backup cannot be restored.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuRestoreError {
    /// A setting is not from [`MCP_D75_MENU_FIELDS`].
    #[error("the menu list has no setting {field}, or another one of this name")]
    UnrecognizedField {
        /// Its name.
        field: &'static str,
    },
    /// The snapshot lacks a setting, a value is malformed, or the menu does not
    /// offer the value of the backup.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

/// Menu settings of a backup that are to go back into a radio.
///
/// [`plan`](Self::plan) compares the chosen settings with those of the radio,
/// [`changes`](Self::changes) shows the differences and [`apply`](Self::apply)
/// writes them. All other settings of the radio stay as they are.
///
/// A backup does not say from which radio it is, so make sure that it is the
/// right one. The radio that is written must be the one of the snapshot: the
/// library compares the serial number.
///
/// ```rust,no_run
/// use kenwood_thd75::{MemoryImage, Radio, memory::{backup::MenuRestore, menu_field}};
/// use kenwood_transport::Transport;
///
/// # async fn restore<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
/// let backup = MemoryImage::open("radio.d75")?;
/// let beep = menu_field("radio.Beep").ok_or("no such setting")?;
/// let snapshot = radio.read_menu_snapshot(&[beep]).await?;
/// let restore = MenuRestore::plan(&snapshot, &backup, &[beep])?;
/// for change in restore.changes() {
///     println!("{:?} -> {:?}", change.before(), change.after());
/// }
/// let written = restore.apply(radio).await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct MenuRestore<'a> {
    snapshot: &'a MenuFieldSnapshot,
    changes: Vec<MenuChange>,
    patches: PatchSet,
}

impl<'a> MenuRestore<'a> {
    /// Compares the settings `fields` in the backup with those in a snapshot.
    ///
    /// [`Radio::read_menu_snapshot`] takes the snapshot from a radio. To see the
    /// changes without one, take it from another image with
    /// [`MemoryImage::menu_snapshot`]. A setting that is named twice counts once.
    /// Equal values are no change, even if the menu does not offer them.
    ///
    /// # Errors
    ///
    /// [`MenuRestoreError::UnrecognizedField`] if a setting is not from the list.
    /// [`MenuRestoreError::Schema`] if the snapshot lacks one, if a value is
    /// malformed and if the menu does not offer the value of the backup.
    pub fn plan(
        snapshot: &'a MenuFieldSnapshot,
        backup: &MemoryImage,
        fields: &[&MenuField],
    ) -> Result<Self, MenuRestoreError> {
        let mut planner = PatchPlanner::new();
        let mut changes = Vec::new();
        let mut selected = HashSet::new();
        for &requested in fields {
            let name = requested.descriptor.name;
            let field = menu_field(name)
                .filter(|field| *field == requested)
                .ok_or(MenuRestoreError::UnrecognizedField { field: name })?;
            if !selected.insert(name) {
                continue;
            }
            let before = snapshot.stored_value(field)?;
            let after = field.read_stored(backup.as_raw())?;
            if before != after {
                field.plan_value(&mut planner, after.as_field_value())?;
                changes.push(MenuChange {
                    field,
                    before,
                    after,
                });
            }
        }
        Ok(Self {
            snapshot,
            changes,
            patches: planner.finish()?,
        })
    }

    /// The settings that will change, in the order of `fields`.
    #[must_use]
    pub fn changes(&self) -> &[MenuChange] {
        &self.changes
    }

    /// The changes, for [`MemoryImage::apply_menu_patches`].
    #[must_use]
    pub const fn patches(&self) -> &PatchSet {
        &self.patches
    }

    /// Writes the changes to the radio and returns the written pages, in ascending
    /// order. Without changes it sends nothing.
    ///
    /// Before the first write, every page that changes must still be as in the
    /// snapshot. After a write the page is read again and compared.
    ///
    /// # Errors
    ///
    /// [`Error::BluetoothControlActive`] if the change would switch off the
    /// Bluetooth that carries this connection, [`Error::MemoryLayoutUnknown`] for a
    /// firmware without this layout and [`Error::McpSnapshotRadioMismatch`] for
    /// another TH-D75 than that of the snapshot; nothing is written then.
    ///
    /// [`Error::McpPageExchange`] if a page differs from the snapshot, in which
    /// case nothing is written, or if a write fails, which can leave earlier pages
    /// changed.
    ///
    /// If the future is dropped, call [`Radio::recover_from_interrupted_mcp`]
    /// before anything else.
    pub async fn apply<T: Transport>(
        self,
        radio: &mut Radio<T>,
    ) -> Result<Vec<WritableMcpPage>, Error> {
        radio
            .compare_exchange_menu_patches(&self.patches, self.snapshot)
            .await
    }
}

#[cfg(test)]
mod tests;
