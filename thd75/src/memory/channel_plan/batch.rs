//! Changes of several channels at once, and of the names of groups.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    ChannelChange, ChannelEntry, ChannelPlan, ChannelPlanError, GroupNameChange, MemoryGroup,
    MemoryImage, NAMES_PER_PAGE, RegularChannel, WritableMcpPage, exchange,
};
use crate::memory::backup::ChannelOrder;
use crate::protocol::programming::GROUP_NAMES_START;
use crate::types::ChannelDisplayName;

impl ChannelPlan {
    /// Replaces several channels in use. The unknown bits of each stay as they are.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under one of the numbers,
    /// [`ChannelPlanError::EmptyReplacement`] if a new entry is empty,
    /// [`ChannelPlanError::RepeatedChannel`] if a number comes twice and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Deletes several channels.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under one of the numbers,
    /// [`ChannelPlanError::RepeatedChannel`] if one comes twice and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Moves channels, each pair from its first number to its second.
    ///
    /// All moves happen at once, so two pairs can swap two channels. A channel
    /// takes everything along, also its group and scan lockout. Its old number
    /// becomes empty if no other channel moves there. The second number must be
    /// empty or the first number of another pair.
    ///
    /// This swaps the channels 10 and 90:
    ///
    /// ```rust
    /// use kenwood_thd75::{MemoryImage, RegularChannel};
    /// use kenwood_thd75::memory::channel_plan::ChannelPlan;
    ///
    /// # fn swap(image: &mut MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
    /// let left = RegularChannel::new(10)?;
    /// let right = RegularChannel::new(90)?;
    /// let plan = ChannelPlan::reorder(image, &[(left, right), (right, left)])?;
    /// plan.apply_to_image(image)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under a first number,
    /// [`ChannelPlanError::Occupied`] if a second number is in use and does not
    /// move, [`ChannelPlanError::RepeatedChannel`] if a first or a second number
    /// comes twice and [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Sorts the channels `selected` among their own numbers. All other channels
    /// stay where they are.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under one of the numbers,
    /// [`ChannelPlanError::RepeatedChannel`] if one comes twice and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Deletes the channels `remove`, which must have the receive frequency and
    /// mode of the channel `keep`.
    ///
    /// [`ChannelAccess::duplicate_groups`](crate::memory::ChannelAccess::duplicate_groups)
    /// finds them. Look at their names, offsets, tones and scan lockout first,
    /// since these may differ. Duplicates that `remove` does not name stay.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::NoDuplicatesSelected`] if `remove` is empty,
    /// [`ChannelPlanError::NotDuplicate`] if a channel has another frequency or
    /// mode, [`ChannelPlanError::RepeatedChannel`] if a number comes twice or
    /// `remove` names `keep`, [`ChannelPlanError::Empty`] if there is no channel
    /// under one of the numbers and [`ChannelPlanError::Memory`] for a malformed
    /// one.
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

    /// Names groups. An empty name removes the name. The channels stay in their
    /// groups.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::RepeatedGroup`] if a group comes twice,
    /// [`ChannelPlanError::Memory`] if its old name is malformed.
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

    /// Takes the names of the groups `selected` from `backup`. The channels stay in
    /// their groups.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::RepeatedGroup`] if a group comes twice,
    /// [`ChannelPlanError::Memory`] if a name is malformed in either image.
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

/// The numbers in ascending order.
fn unique(selected: &[RegularChannel]) -> Result<BTreeSet<RegularChannel>, ChannelPlanError> {
    let mut numbers = BTreeSet::new();
    for &number in selected {
        if !numbers.insert(number) {
            return Err(ChannelPlanError::RepeatedChannel(number));
        }
    }
    Ok(numbers)
}

/// The page of the name of a group.
pub(super) fn group_page(group: MemoryGroup) -> WritableMcpPage {
    let page = u16::try_from(usize::from(group) / NAMES_PER_PAGE)
        .unwrap_or_else(|_| unreachable!("memory groups fit in u16"));
    WritableMcpPage::new(GROUP_NAMES_START + page)
        .unwrap_or_else(|_| unreachable!("group names occupy writable pages"))
}
