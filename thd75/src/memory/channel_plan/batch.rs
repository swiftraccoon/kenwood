//! Explicit slot moves, bulk changes and memory-group labels.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    ChannelChange, ChannelEntry, ChannelPlan, ChannelPlanError, GroupNameChange, MemoryGroup,
    MemoryImage, NAMES_PER_PAGE, RegularChannel, WritableMcpPage, exchange,
};
use crate::memory::backup::ChannelOrder;
use crate::protocol::programming::GROUP_NAMES_START;
use crate::types::ChannelDisplayName;

impl ChannelPlan {
    /// Replace the decoded fields of multiple programmed slots, retaining
    /// each destination's unidentified bits. Every selected slot participates
    /// in the page comparison if any slot changes.
    ///
    /// # Errors
    ///
    /// Rejects repeated slots, empty replacements, vacant destinations and
    /// malformed records before returning a plan.
    pub fn edit_many(
        current: &MemoryImage,
        entries: &[ChannelEntry],
    ) -> Result<Self, ChannelPlanError> {
        let mut changes = BTreeMap::new();
        for entry in entries {
            let number = entry.number();
            if !entry.is_programmed() {
                return Err(ChannelPlanError::EmptyReplacement(number));
            }
            let before = Self::programmed(current, number)?;
            let after = entry.preserving_opaque_bits(&before)?;
            if changes
                .insert(number, ChannelChange::new(before, after))
                .is_some()
            {
                return Err(ChannelPlanError::RepeatedChannel(number));
            }
        }
        Self::plan(current, changes.into_values().collect())
    }

    /// Clear exactly the selected programmed slots in a single plan.
    ///
    /// # Errors
    ///
    /// Rejects repeated, empty or malformed slots.
    pub fn delete_many(
        current: &MemoryImage,
        selected: &[RegularChannel],
    ) -> Result<Self, ChannelPlanError> {
        let mut changes = Vec::with_capacity(selected.len());
        for number in unique(selected)? {
            let before = Self::programmed(current, number)?;
            changes.push(ChannelChange::new(before, ChannelEntry::empty(number)));
        }
        Self::plan(current, changes)
    }

    /// Move each programmed source to its paired destination simultaneously.
    /// A destination may be occupied only when it is also a source, so
    /// swaps and cycles preserve all records. A vacated source becomes
    /// empty. Group, lockout and opaque fields travel with the channel.
    ///
    /// # Errors
    ///
    /// Rejects repeated sources, repeated destinations, empty sources,
    /// malformed slots and occupied destinations outside the source set.
    pub fn reorder(
        current: &MemoryImage,
        moves: &[(RegularChannel, RegularChannel)],
    ) -> Result<Self, ChannelPlanError> {
        let mut sources = BTreeSet::new();
        let mut destinations = BTreeMap::new();
        for &(source, destination) in moves {
            if !sources.insert(source) {
                return Err(ChannelPlanError::RepeatedChannel(source));
            }
            let entry = Self::programmed(current, source)?.at(destination);
            if destinations.insert(destination, entry).is_some() {
                return Err(ChannelPlanError::RepeatedChannel(destination));
            }
        }
        let mut selected = sources.clone();
        selected.extend(destinations.keys());
        let mut changes = Vec::with_capacity(selected.len());
        for number in selected {
            let before = current.channels().get(number)?;
            if before.is_programmed() && !sources.contains(&number) {
                return Err(ChannelPlanError::Occupied(number));
            }
            let after = destinations
                .remove(&number)
                .unwrap_or_else(|| ChannelEntry::empty(number));
            changes.push(ChannelChange::new(before, after));
        }
        Self::build(current, changes, true)
    }

    /// Sort the selected programmed channels into those same slot numbers,
    /// leaving every unselected slot in place. Equal keys retain ascending
    /// source-slot order regardless of the order supplied by the caller.
    ///
    /// # Errors
    ///
    /// Rejects repeated, empty or malformed slots.
    pub fn sort(
        current: &MemoryImage,
        selected: &[RegularChannel],
        order: ChannelOrder,
    ) -> Result<Self, ChannelPlanError> {
        let slots = unique(selected)?;
        let mut entries = slots
            .iter()
            .map(|&number| Self::programmed(current, number))
            .collect::<Result<Vec<_>, _>>()?;
        order.sort(&mut entries);
        let moves = entries
            .iter()
            .map(ChannelEntry::number)
            .zip(slots)
            .collect::<Vec<_>>();
        Self::reorder(current, &moves)
    }

    /// Keep `keep` and remove only the explicitly listed members of its
    /// duplicate set. Matching uses receive frequency and mode, so inspect
    /// differing names, shifts, tones and lockout settings before applying.
    /// The keeper's complete pages are compared before the first write.
    ///
    /// # Errors
    ///
    /// Rejects an empty removal list, repeated slots, the keeper in the
    /// removal list, mismatched frequency or mode and empty or malformed slots.
    pub fn resolve_duplicates(
        current: &MemoryImage,
        keep: RegularChannel,
        remove: &[RegularChannel],
    ) -> Result<Self, ChannelPlanError> {
        if remove.is_empty() {
            return Err(ChannelPlanError::NoDuplicatesSelected);
        }
        let keeper = Self::programmed(current, keep)?;
        let key = keeper.duplicate_key();
        let mut planned = vec![ChannelChange::new(keeper.clone(), keeper)];
        for number in unique(remove)? {
            if number == keep {
                return Err(ChannelPlanError::RepeatedChannel(keep));
            }
            let before = Self::programmed(current, number)?;
            if before.duplicate_key() != key {
                return Err(ChannelPlanError::NotDuplicate {
                    keep,
                    remove: number,
                });
            }
            planned.push(ChannelChange::new(before, ChannelEntry::empty(number)));
        }
        Self::plan(current, planned)
    }

    /// Rename selected memory groups. An empty name clears a label without
    /// changing group membership. Unchanged selections guard their entire
    /// page when at least one label changes.
    ///
    /// # Errors
    ///
    /// Rejects repeated group numbers and malformed selected labels.
    pub fn rename_groups(
        current: &MemoryImage,
        labels: &[(MemoryGroup, ChannelDisplayName)],
    ) -> Result<Self, ChannelPlanError> {
        let mut candidate = current.clone();
        let mut selected = BTreeSet::new();
        let mut group_changes = Vec::new();
        for (group, name) in labels {
            if !selected.insert(*group) {
                return Err(ChannelPlanError::RepeatedGroup(*group));
            }
            let before = current.channels().group_name(*group)?;
            if before != *name {
                candidate.channels_mut().set_group_name(*group, name)?;
                group_changes.push(GroupNameChange {
                    group: *group,
                    before,
                    after: name.clone(),
                });
            }
        }
        group_changes.sort_unstable_by_key(|change| change.group);
        let mut exchanges = Vec::new();
        if !group_changes.is_empty() {
            let pages = selected
                .into_iter()
                .map(group_page)
                .collect::<BTreeSet<_>>();
            exchanges.extend(
                pages
                    .into_iter()
                    .map(|page| exchange(page, current, &candidate)),
            );
        }
        Ok(Self {
            changes: Vec::new(),
            group_changes,
            exchanges,
        })
    }

    /// Restore selected group labels from another image, leaving group
    /// assignments and other labels intact.
    ///
    /// # Errors
    ///
    /// Rejects repeated group numbers and malformed selected labels in
    /// either image.
    pub fn restore_groups(
        current: &MemoryImage,
        backup: &MemoryImage,
        selected: &[MemoryGroup],
    ) -> Result<Self, ChannelPlanError> {
        let labels = selected
            .iter()
            .map(|&group| {
                backup
                    .channels()
                    .group_name(group)
                    .map(|name| (group, name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::rename_groups(current, &labels)
    }
}

fn unique(selected: &[RegularChannel]) -> Result<BTreeSet<RegularChannel>, ChannelPlanError> {
    let mut numbers = BTreeSet::new();
    for &number in selected {
        if !numbers.insert(number) {
            return Err(ChannelPlanError::RepeatedChannel(number));
        }
    }
    Ok(numbers)
}

pub(super) fn group_page(group: MemoryGroup) -> WritableMcpPage {
    let page = u16::try_from(usize::from(group) / NAMES_PER_PAGE)
        .unwrap_or_else(|_| unreachable!("memory groups fit in u16"));
    WritableMcpPage::new(GROUP_NAMES_START + page)
        .unwrap_or_else(|_| unreachable!("group names occupy writable pages"))
}
