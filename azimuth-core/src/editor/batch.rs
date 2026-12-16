//! Multi-slot and group changes against one immutable radio read.

use std::sync::Arc;

use kenwood_thd75::memory::backup::ChannelOrder;
use kenwood_thd75::types::{ChannelDisplayName, MemoryGroup, RegularChannel};

use super::{AutomationError, ChannelPlan, MemoryBook, MemoryForm, MemoryPreview, invalid};

/// A single assignment in a simultaneous move or swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MemoryMove {
    /// Occupied source slot from 0 through 999.
    pub source: u16,
    /// Empty slot or another selected source from 0 through 999.
    pub destination: u16,
}

/// A group label. An empty name clears the label.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GroupLabel {
    /// Memory group from 0 through 29.
    pub group: u8,
    /// Up to 16 printable ASCII bytes.
    pub name: String,
}

/// A proposed group label change in the direction of the preview.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GroupLabelDifference {
    /// Memory group from 0 through 29.
    pub group: u8,
    /// Label in the comparison image.
    pub before: String,
    /// Label after verification.
    pub after: String,
}

/// Ascending order within the selected slots, breaking ties by slot number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryOrder {
    /// Receive frequency in hertz.
    Frequency,
    /// Display name in ASCII order.
    Name,
    /// Memory group number.
    Group,
}

/// One batch candidate. All assignments are validated before the preview.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryBatch {
    /// Replace visible fields of programmed channels, preserving opaque bits.
    Edit {
        /// Complete candidate records, one per selected slot.
        entries: Vec<MemoryForm>,
    },
    /// Delete programmed slots.
    Delete {
        /// Distinct slots to clear.
        slots: Vec<u16>,
    },
    /// Move records simultaneously. Cycles and swaps retain every source.
    Move {
        /// Pair each source with exactly one distinct destination.
        moves: Vec<MemoryMove>,
    },
    /// Rearrange records within their existing slot numbers.
    Sort {
        /// Distinct programmed slots.
        slots: Vec<u16>,
        /// Ascending sort key.
        order: MemoryOrder,
    },
    /// Remove selected channels matching a keeper's frequency and mode.
    ResolveDuplicates {
        /// Guard this programmed channel without deleting it.
        keep: u16,
        /// Other programmed matches to remove.
        remove: Vec<u16>,
    },
    /// Change labels without changing group membership.
    RenameGroups {
        /// One replacement per selected group.
        labels: Vec<GroupLabel>,
    },
}

fn slot(number: u16) -> Result<RegularChannel, AutomationError> {
    RegularChannel::new(number).map_err(invalid)
}

fn selected(numbers: &[u16]) -> Result<Vec<RegularChannel>, AutomationError> {
    numbers.iter().copied().map(slot).collect()
}

#[uniffi::export]
impl MemoryBook {
    /// Read all group labels in number order from this snapshot.
    ///
    /// # Errors
    ///
    /// Returns a channel error for a malformed label.
    pub fn group_labels(&self) -> Result<Vec<GroupLabel>, AutomationError> {
        MemoryGroup::all()
            .map(|group| {
                let name = self.image.channels().group_name(group).map_err(invalid)?;
                Ok(GroupLabel {
                    group: group.as_raw(),
                    name: name.as_str().to_owned(),
                })
            })
            .collect()
    }

    /// Validate a batch and build a serial-bound comparison without radio I/O.
    ///
    /// # Errors
    ///
    /// Rejects empty changes, repeated or invalid selections, malformed records,
    /// occupied move targets outside the source set and mismatched duplicates.
    pub fn preview_batch(
        &self,
        batch: &MemoryBatch,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let plan = match batch {
            MemoryBatch::Edit { entries } => {
                let records = entries
                    .iter()
                    .map(MemoryForm::entry)
                    .collect::<Result<Vec<_>, _>>()?;
                ChannelPlan::edit_many(&self.image, &records)
            }
            MemoryBatch::Move { moves } => {
                let assignments = moves
                    .iter()
                    .map(|item| Ok((slot(item.source)?, slot(item.destination)?)))
                    .collect::<Result<Vec<_>, AutomationError>>()?;
                ChannelPlan::reorder(&self.image, &assignments)
            }
            MemoryBatch::Sort { slots, order } => {
                let key = match order {
                    MemoryOrder::Frequency => ChannelOrder::Frequency,
                    MemoryOrder::Name => ChannelOrder::Name,
                    MemoryOrder::Group => ChannelOrder::Group,
                };
                ChannelPlan::sort(&self.image, &selected(slots)?, key)
            }
            MemoryBatch::Delete { slots } => {
                ChannelPlan::delete_many(&self.image, &selected(slots)?)
            }
            MemoryBatch::ResolveDuplicates { keep, remove } => {
                ChannelPlan::resolve_duplicates(&self.image, slot(*keep)?, &selected(remove)?)
            }
            MemoryBatch::RenameGroups { labels } => {
                let assignments = labels
                    .iter()
                    .map(|item| {
                        Ok((
                            MemoryGroup::new(item.group).map_err(invalid)?,
                            ChannelDisplayName::new(&item.name).map_err(invalid)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, AutomationError>>()?;
                ChannelPlan::rename_groups(&self.image, &assignments)
            }
        };
        self.preview(plan.map_err(invalid)?)
    }
}

#[uniffi::export]
impl MemoryPreview {
    /// Return changed group labels in number order, reversing the labels on rollback.
    #[must_use]
    pub fn group_differences(&self) -> Vec<GroupLabelDifference> {
        self.plan
            .group_changes()
            .iter()
            .map(|change| {
                let (before, after) = if self.rollback.is_some() {
                    (&change.after, &change.before)
                } else {
                    (&change.before, &change.after)
                };
                GroupLabelDifference {
                    group: change.group.as_raw(),
                    before: before.as_str().to_owned(),
                    after: after.as_str().to_owned(),
                }
            })
            .collect()
    }
}
