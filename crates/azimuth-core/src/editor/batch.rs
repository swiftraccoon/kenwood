//! Changes of several memories, and of the names of groups.

use std::sync::Arc;

use kenwood_thd75::memory::backup::ChannelOrder;
use kenwood_thd75::types::{ChannelDisplayName, MemoryGroup, RegularChannel};

use super::{AutomationError, ChannelPlan, MemoryBook, MemoryForm, MemoryPreview, invalid};

/// A memory and its new number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MemoryMove {
    /// Number of the memory, 0 to 999.
    pub source: u16,
    /// Its new number: that of an empty memory, or of one that moves too.
    pub destination: u16,
}

/// Name of a memory group.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GroupLabel {
    /// Number of the group, 0 to 29.
    pub group: u8,
    /// Name of at most 16 printable ASCII characters. Empty for none.
    pub name: String,
}

/// A change of a group's name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GroupLabelDifference {
    /// Number of the group, 0 to 29.
    pub group: u8,
    /// Its name now.
    pub before: String,
    /// Its name after the change.
    pub after: String,
}

/// What memories are sorted by, lowest first. Equal ones keep their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryOrder {
    /// Receive frequency.
    Frequency,
    /// Name, in the order of the ASCII codes.
    Name,
    /// Number of the group.
    Group,
}

/// A change of several memories or names at once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryBatch {
    /// Replace memories that are not empty.
    Edit {
        /// One filled form for each memory.
        entries: Vec<MemoryForm>,
    },
    /// Delete memories.
    Delete {
        /// Numbers of the memories, each once.
        slots: Vec<u16>,
    },
    /// Give memories new numbers. Two memories can change places.
    Move {
        /// One entry for each memory that moves.
        moves: Vec<MemoryMove>,
    },
    /// Sort memories among the numbers that they have.
    Sort {
        /// Numbers of the memories, each once. None may be empty.
        slots: Vec<u16>,
        /// What to sort by.
        order: MemoryOrder,
    },
    /// Delete memories that have the receive frequency and mode of another one.
    ResolveDuplicates {
        /// Number of the memory that stays.
        keep: u16,
        /// Numbers of the memories to delete.
        remove: Vec<u16>,
    },
    /// Name memory groups. Their memories stay as they are.
    RenameGroups {
        /// One new name for each group.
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
    /// Return the names of all 30 groups, in the order of their numbers.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if one cannot be decoded.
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

    /// Preview a change of several memories or names.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if nothing would change, a
    /// number or field is wrong or given twice, a memory would be overwritten, or a
    /// memory to delete is no duplicate.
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
    /// Return the changed names of groups, in the order of their numbers.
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
