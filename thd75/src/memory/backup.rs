//! Compare settings and regular channels in two TH-D75 memory images.
//!
//! Use [`MemoryImage::from_raw`] for an MCP backup or
//! [`RadioConfig::memory_image`](crate::sdcard::config::RadioConfig::memory_image)
//! for a parsed SD card configuration. [`MemoryImage::menu_changes`] compares
//! stored values, including off-menu choices. [`MenuRestore`] checks the
//! writable domain before applying selected changes. Only [`MenuRestore::apply`]
//! performs radio I/O.
//!
//! ```
//! use kenwood_thd75::{MemoryImage, memory::backup::{ChannelOrder, ChannelQuery}};
//! use kenwood_thd75::types::{ChannelDisplayName, ChannelMode};
//!
//! # fn compare(before: &MemoryImage, after: &MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
//! for change in before.menu_changes(after)? {
//!     println!("{} changed", change.field().descriptor.name);
//! }
//! for change in before.channel_changes(after)? {
//!     println!("Channel {} changed", change.after().number());
//! }
//! let query = ChannelQuery {
//!     name_contains: Some(ChannelDisplayName::new("park")?),
//!     mode: Some(ChannelMode::Fm),
//!     order: ChannelOrder::Frequency,
//!     ..ChannelQuery::default()
//! };
//! for channel in after.channels().search(&query)? {
//!     println!("{} {}", channel.number(), channel.name());
//! }
//! # Ok(())
//! # }
//! ```

use std::collections::{HashMap, HashSet};
use std::path::Path;

use kenwood_schema::DecodedFieldValue;
use kenwood_transport::Transport;

use super::{
    ChannelAccess, ChannelEntry, MCP_D75_MENU_FIELDS, MemoryError, MemoryImage, MenuField,
    PatchPlanner, PatchSet, SchemaError, menu_field,
};
use crate::protocol::programming::PAGE_SIZE;
use crate::radio::menu::MenuFieldSnapshot;
use crate::sdcard::config::RadioConfig;
use crate::types::{ChannelDisplayName, ChannelMode, Frequency, MemoryGroup};
use crate::{Error, McpPage, Radio, WritableMcpPage};

/// A catalog field whose decoded value differs between two images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuChange {
    field: &'static MenuField,
    before: DecodedFieldValue,
    after: DecodedFieldValue,
}

impl MenuChange {
    /// Catalog entry, including units and option labels.
    #[must_use]
    pub const fn field(&self) -> &'static MenuField {
        self.field
    }

    /// Stored value in the original image or expected radio snapshot.
    #[must_use]
    pub const fn before(&self) -> &DecodedFieldValue {
        &self.before
    }

    /// Stored value in the second image or desired backup.
    #[must_use]
    pub const fn after(&self) -> &DecodedFieldValue {
        &self.after
    }
}

/// A regular slot that was added, removed or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelChange {
    before: ChannelEntry,
    after: ChannelEntry,
}

impl ChannelChange {
    /// Pair the validated versions of one selected slot.
    pub(super) const fn new(before: ChannelEntry, after: ChannelEntry) -> Self {
        Self { before, after }
    }

    /// Original entry. An empty slot identifies an addition.
    #[must_use]
    pub const fn before(&self) -> &ChannelEntry {
        &self.before
    }

    /// Replacement at the same channel number. An empty slot identifies a removal.
    #[must_use]
    pub const fn after(&self) -> &ChannelEntry {
        &self.after
    }
}

/// A changed memory-group display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupNameChange {
    /// Memory group whose label changed.
    pub group: MemoryGroup,
    /// Original label, including any spaces.
    pub before: ChannelDisplayName,
    /// Replacement label, empty for a cleared name.
    pub after: ChannelDisplayName,
}

/// A physical page with at least one differing byte in two memory images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageChange {
    page: McpPage,
    first_offset: usize,
    count: usize,
}

impl PageChange {
    /// Physical MCP page, including factory pages when they differ.
    #[must_use]
    pub const fn page(self) -> McpPage {
        self.page
    }

    /// Zero-based byte offset in the complete memory image, excluding any file header.
    #[must_use]
    pub const fn first_offset(self) -> usize {
        self.first_offset
    }

    /// Number of differing bytes within this page, from 1 through 256.
    #[must_use]
    pub const fn changed_bytes(self) -> usize {
        self.count
    }
}

/// Summary of one consecutive pair of memory images, excluding file headers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BackupDelta {
    /// Formerly empty regular slots that became programmed.
    pub added: usize,
    /// Formerly programmed regular slots that became empty.
    pub removed: usize,
    /// Slots programmed in both images whose stored records differ.
    pub edited: usize,
    /// Number of changed memory-group names.
    pub group_names: usize,
    /// All changed 256-byte pages, including settings, padding and unused records.
    pub pages: usize,
}

impl MemoryImage {
    /// Compare every byte and yield changed pages in ascending address order.
    ///
    /// This includes saved VFO records, unused slots, padding and read-only
    /// pages. A page difference identifies where to inspect the images. It
    /// does not authorize copying a page to the radio.
    ///
    /// ```
    /// # use kenwood_thd75::MemoryImage;
    /// # fn inspect(original: &MemoryImage, current: &MemoryImage) {
    /// for change in original.page_changes(current) {
    ///     println!("Page {} first differs at {:#x}", change.page().as_raw(), change.first_offset());
    /// }
    /// # }
    /// ```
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

    /// Summarize changes from this snapshot to `later`. A move counts as
    /// a removal and an addition when its destination was vacant. Changes
    /// outside the decoded channel records still contribute to the page count.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] for malformed channel or group records.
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

    /// Decode a raw MCP image or a complete SD card configuration.
    ///
    /// The path supplies only the extension. A case-insensitive `.d75`
    /// extension always requires a valid header, even if a truncated file
    /// has the exact size of a raw image. Other names accept a raw image of
    /// [`TOTAL_SIZE`](crate::protocol::programming::TOTAL_SIZE) bytes or a
    /// complete configuration with its header. No file is opened.
    ///
    /// # Errors
    ///
    /// Returns [`crate::SdCardError`] for a wrong size, unrecognized
    /// configuration model or invalid memory image.
    pub fn from_backup_bytes(path: &Path, bytes: Vec<u8>) -> Result<Self, crate::SdCardError> {
        if bytes.len() == crate::protocol::programming::TOTAL_SIZE
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("d75"))
        {
            return Self::from_raw(bytes)
                .map_err(|source| crate::SdCardError::InvalidMemoryImage { source });
        }
        RadioConfig::from_bytes(&bytes).map(RadioConfig::into_memory_image)
    }

    /// Compare generated menu settings in catalog order.
    ///
    /// Byte-identical fields need no decoding. A neighboring bit change in
    /// the same byte is omitted when the decoded value is unchanged.
    /// Stored numeric values outside writable choices remain visible.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError`] for malformed storage in either side of a
    /// changed field span. No partial result is returned.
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

    /// Compare populated regular channels in channel-number order.
    ///
    /// Each change retains both complete typed records, including the name,
    /// group, scan lockout and preserved unknown bits. Slots empty on both
    /// sides are ignored, even if their unused bytes differ.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ParseError`] if either slot fails decoding.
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

    /// Compare all memory-group names in group-number order.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ParseError`] for an invalid group name.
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

/// Primary sort key for populated channels. Ties use channel-number order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ChannelOrder {
    /// Ascending channel number.
    #[default]
    Number,
    /// Ascending receive frequency in hertz.
    Frequency,
    /// Display name in ASCII byte order.
    Name,
    /// Ascending memory-group number.
    Group,
}

/// Intersection of filters for [`ChannelAccess::search`].
///
/// The default selects every populated regular channel in number order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ChannelQuery {
    /// Case-insensitive ASCII substring, preserving leading and trailing spaces.
    pub name_contains: Option<ChannelDisplayName>,
    /// Exact memory group.
    pub group: Option<MemoryGroup>,
    /// Exact stored mode.
    pub mode: Option<ChannelMode>,
    /// Exact receive frequency.
    pub frequency: Option<Frequency>,
    /// Keep every match sharing receive frequency and mode with another
    /// matched channel. Tones, offsets, names and groups may differ.
    pub duplicates_only: bool,
    /// Output order, independent of duplicate detection.
    pub order: ChannelOrder,
}

impl ChannelAccess<'_> {
    /// Select populated regular channels, then identify repeated frequency
    /// and mode pairs within the selection and sort the results.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ParseError`] for malformed channel data,
    /// including entries that a filter would otherwise exclude.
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

    /// Return sets of two or more programmed channels that share receive
    /// frequency and mode. Groups are ordered by first slot, with members
    /// in slot order. Differences in tones, offsets and names remain visible.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] for malformed records.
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
    /// Apply a stable primary sort to entries already in slot order.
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

/// A selected backup field or value cannot be restored.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuRestoreError {
    /// The supplied entry is missing from the generated catalog or differs from it.
    #[error("unknown or altered menu field {field}")]
    UnrecognizedField {
        /// Supplied field name.
        field: &'static str,
    },
    /// Snapshot coverage, decoding or patch validation failed.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

/// A selective restore bound to the snapshot used for its preview.
///
/// The backup supplies values only. Page bytes outside selected fields
/// come from the expected snapshot. The snapshot and backup carry no radio
/// serial number. Retain the original [`Radio`] from inspection through
/// application to keep its recovery identity.
///
/// ```no_run
/// use kenwood_thd75::{MemoryImage, Radio, memory::{backup::MenuRestore, menu_field}};
/// use kenwood_transport::Transport;
///
/// # async fn restore<T: Transport>(radio: &mut Radio<T>, backup: &MemoryImage)
/// #     -> Result<(), Box<dyn std::error::Error>> {
/// let field = menu_field("radio.Beep").ok_or("unknown menu field")?;
/// let _identity = radio.inspect_cat().await?;
/// let snapshot = radio.read_menu_snapshot(&[field]).await?;
/// let plan = MenuRestore::plan(&snapshot, backup, &[field])?;
/// for change in plan.changes() {
///     println!("{} {:?} -> {:?}", change.field().descriptor.name, change.before(), change.after());
/// }
/// # let apply = false;
/// if apply {
///     let _verified = plan.apply(radio).await?;
/// }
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
    /// Preview selected settings without I/O. Repeated selections are
    /// coalesced in first-occurrence order. Unchanged fields, including
    /// matching off-menu stored values, produce no patch.
    ///
    /// # Errors
    ///
    /// Returns [`MenuRestoreError::UnrecognizedField`] for noncatalog entries.
    /// [`MenuRestoreError::Schema`] retains a missing page, malformed stored
    /// value, unwritable replacement or conflicting patch. Failure discards
    /// the entire plan.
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

    /// Changed settings in first-selection order.
    #[must_use]
    pub fn changes(&self) -> &[MenuChange] {
        &self.changes
    }

    /// Masked assignments for offline preview with [`MemoryImage::apply_menu_patches`].
    #[must_use]
    pub const fn patches(&self) -> &PatchSet {
        &self.patches
    }

    /// Check model and firmware, compare all patched pages byte-for-byte,
    /// then write and verify changed pages in ascending order. The returned
    /// list covers verified writes. An empty plan performs no I/O.
    ///
    /// # Errors
    ///
    /// [`Error::BluetoothControlActive`] rejects disabling the current
    /// Bluetooth control link. [`Error::McpUnsupportedSchemaTarget`] rejects
    /// an incompatible target before programming. [`Error::McpPageExchange`] retains compare, write
    /// and cleanup failures. A stale page prevents every write. Later failures
    /// can leave earlier pages changed. Cancellation during MCP requires
    /// [`Radio::recover_from_interrupted_mcp`] on the retained radio.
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
