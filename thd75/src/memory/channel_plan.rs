//! Guarded programming of regular memory channels and group names.
//!
//! A [`ChannelPlan`] copies complete 256-byte pages for the selected slots.
//! Each slot has three records, often sharing pages with other channels.
//! Even a rename compares all three pages before writing. A batch that
//! moves or removes slots retires the affected flags first, writes the
//! data and names, then publishes new flags. Each write requires a matching
//! readback. The radio cannot commit a batch atomically.
//!
//! # Examples
//!
//! ```rust,no_run
//! use kenwood_thd75::{ChannelDisplayName, Radio, RegularChannel};
//! use kenwood_thd75::memory::{MemoryImage, channel_plan::ChannelPlan};
//! use kenwood_transport::Transport;
//!
//! # async fn example<T: Transport>(radio: &mut Radio<T>, current: &MemoryImage)
//! #     -> Result<(), Box<dyn std::error::Error>> {
//! let number = RegularChannel::new(42)?;
//! let entry = current.channels().get(number)?
//!     .with_name(ChannelDisplayName::new("LOCAL")?);
//! let plan = ChannelPlan::edit(current, &entry)?;
//! let mut preview = current.clone();
//! plan.apply_to_image(&mut preview)?;
//! let receipt = plan.apply(radio).await?;
//! // Restore the original bytes only if the radio and channel records still match.
//! let restored = receipt.rollback(radio).await?;
//! # Ok(())
//! # }
//! ```

use std::collections::BTreeSet;

use crate::WritableMcpPage;
use crate::protocol::programming::{
    CHANNEL_DATA_START, CHANNEL_FLAGS_START, CHANNEL_NAMES_START, CHANNELS_PER_MEMGROUP,
    FLAG_RECORD_SIZE, NAMES_PER_PAGE, PAGE_SIZE,
};
use crate::radio::programming::McpPageExchange;
use crate::types::{MemoryGroup, RegularChannel};

use super::backup::{ChannelChange, GroupNameChange};
use super::{ChannelEntry, MemoryError, MemoryImage};

mod batch;
mod draft;
mod transfer;
pub use draft::ChannelDraft;
pub use transfer::{ChannelProgramError, ChannelReceipt, ChannelWriteFailure};

#[cfg(test)]
mod tests;

/// A channel selection, snapshot or proposed replacement could not be used.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChannelPlanError {
    /// The selected slot could not be decoded or encoded.
    #[error(transparent)]
    Memory(#[from] MemoryError),
    /// Creating this slot would overwrite a programmed channel.
    #[error("channel {0} is already programmed")]
    Occupied(RegularChannel),
    /// Editing or deleting requires a programmed slot.
    #[error("channel {0} is empty")]
    Empty(RegularChannel),
    /// The replacement for a creation or edit is an empty slot.
    #[error("supply a programmed replacement for channel {0}")]
    EmptyReplacement(RegularChannel),
    /// The same slot appears twice as a source or twice as a destination.
    #[error("channel {0} appears twice in the selection")]
    RepeatedChannel(RegularChannel),
    /// Two names were supplied for the same memory group.
    #[error("group {0} appears twice in the selection")]
    RepeatedGroup(MemoryGroup),
    /// A duplicate resolution selected no removals.
    #[error("select at least one duplicate channel to remove")]
    NoDuplicatesSelected,
    /// A removal differs in receive frequency or mode from the keeper.
    #[error("channel {remove} differs in frequency or mode from channel {keep}")]
    NotDuplicate {
        /// Programmed slot that must survive.
        keep: RegularChannel,
        /// Proposed removal that failed comparison.
        remove: RegularChannel,
    },
    /// A full destination page differs from the expected snapshot.
    #[error("channel page 0x{0:04X} changed, refresh the snapshot")]
    StalePage(WritableMcpPage),
}

/// A preview and its exact page comparisons for one or more regular slots.
///
/// The plan owns its bytes. Editing the source image later cannot change
/// the values compared on [`Self::apply`]. See the
/// [module example](crate::memory::channel_plan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlan {
    changes: Vec<ChannelChange>,
    group_changes: Vec<GroupNameChange>,
    exchanges: Vec<McpPageExchange>,
}

impl ChannelPlan {
    /// Program an empty slot from a complete typed entry.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Occupied`] for an existing channel,
    /// [`ChannelPlanError::EmptyReplacement`] for an empty entry or
    /// [`ChannelPlanError::Memory`] for a malformed record.
    pub fn create(current: &MemoryImage, entry: &ChannelEntry) -> Result<Self, ChannelPlanError> {
        let number = entry.number();
        if !entry.is_programmed() {
            return Err(ChannelPlanError::EmptyReplacement(number));
        }
        let before = current.channels().get(number)?;
        if before.is_programmed() {
            return Err(ChannelPlanError::Occupied(number));
        }
        Self::plan(current, vec![ChannelChange::new(before, entry.clone())])
    }

    /// Replace the known settings of a programmed channel. Unidentified
    /// bits in the flags, signaling codes and cross-tone fields come from
    /// the original slot. For a rename use [`ChannelEntry::with_name`].
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Empty`] for an unoccupied slot,
    /// [`ChannelPlanError::EmptyReplacement`] for an empty candidate or
    /// [`ChannelPlanError::Memory`] for a malformed record.
    pub fn edit(current: &MemoryImage, entry: &ChannelEntry) -> Result<Self, ChannelPlanError> {
        Self::edit_many(current, std::slice::from_ref(entry))
    }

    /// Erase one programmed channel using [`ChannelEntry::empty`].
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Empty`] for an unoccupied slot or
    /// [`ChannelPlanError::Memory`] for a malformed record.
    pub fn delete(current: &MemoryImage, number: RegularChannel) -> Result<Self, ChannelPlanError> {
        Self::delete_many(current, &[number])
    }

    /// Copy all three records, including group, lockout and unidentified
    /// bits, from a programmed source to an empty destination. Both slots
    /// participate in the page comparison before the first write.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Empty`] for a vacant source,
    /// [`ChannelPlanError::Occupied`] for a programmed destination or
    /// [`ChannelPlanError::Memory`] for a malformed record.
    pub fn copy(
        current: &MemoryImage,
        source: RegularChannel,
        destination: RegularChannel,
    ) -> Result<Self, ChannelPlanError> {
        let original = Self::programmed(current, source)?;
        let before = current.channels().get(destination)?;
        if before.is_programmed() {
            return Err(ChannelPlanError::Occupied(destination));
        }
        let copy = original.clone().at(destination);
        Self::plan(
            current,
            vec![
                ChannelChange::new(original.clone(), original),
                ChannelChange::new(before, copy),
            ],
        )
    }

    fn programmed(
        image: &MemoryImage,
        number: RegularChannel,
    ) -> Result<ChannelEntry, ChannelPlanError> {
        let entry = image.channels().get(number)?;
        if entry.is_programmed() {
            Ok(entry)
        } else {
            Err(ChannelPlanError::Empty(number))
        }
    }

    /// Restore the three exact records of each selected slot from `backup`,
    /// including opaque bits. An empty backup slot clears a programmed
    /// destination. Duplicate selections are coalesced in channel order.
    /// Unselected slots and page padding always come from `current`.
    /// When any slot changes, even the selected slots that already match
    /// the backup must still match at application time.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Memory`] if any selected record is malformed.
    pub fn restore(
        current: &MemoryImage,
        backup: &MemoryImage,
        selected: &[RegularChannel],
    ) -> Result<Self, ChannelPlanError> {
        let numbers = selected.iter().copied().collect::<BTreeSet<_>>();
        let mut changes = Vec::with_capacity(numbers.len());
        for number in numbers {
            changes.push(ChannelChange::new(
                current.channels().get(number)?,
                backup.channels().get(number)?,
            ));
        }
        Self::plan(current, changes)
    }

    pub(super) fn plan(
        current: &MemoryImage,
        changes: Vec<ChannelChange>,
    ) -> Result<Self, ChannelPlanError> {
        Self::build(current, changes, false)
    }

    fn build(
        current: &MemoryImage,
        mut changes: Vec<ChannelChange>,
        moving: bool,
    ) -> Result<Self, ChannelPlanError> {
        let mut exchanges = Vec::new();
        if changes
            .iter()
            .all(|change| change.before() == change.after())
        {
            return Ok(Self {
                changes: Vec::new(),
                group_changes: Vec::new(),
                exchanges,
            });
        }
        let mut candidate = current.clone();
        let mut payload = BTreeSet::new();
        let mut flags = BTreeSet::new();
        let mut retire = BTreeSet::new();
        for change in &changes {
            let entry = change.after();
            let [flag, data, name] = channel_pages(entry.number());
            let _flag = flags.insert(flag);
            let _data = payload.insert(data);
            let _name = payload.insert(name);
            if change.before().is_programmed()
                && (!entry.is_programmed() || (moving && change.before() != entry))
            {
                candidate
                    .channels_mut()
                    .set(&ChannelEntry::empty(entry.number()))?;
                let _removed = retire.insert(flag);
            }
        }
        // Retire moved and deleted slots before replacing their data.
        // Publish new flags only after verifying the new data and names.
        for &flag in &retire {
            exchanges.push(exchange(flag, current, &candidate));
        }
        changes.retain(|change| change.before() != change.after());
        for change in &changes {
            candidate.channels_mut().set(change.after())?;
        }
        for page in payload {
            exchanges.push(exchange(page, current, &candidate));
        }
        for flag in flags {
            let expected = exchanges
                .iter()
                .find(|step| step.page() == flag)
                .map_or_else(|| page_bytes(current, flag), McpPageExchange::replacement);
            let replacement = page_bytes(&candidate, flag);
            if !retire.contains(&flag) || expected != replacement {
                exchanges.push(McpPageExchange::new(flag, *expected, *replacement));
            }
        }
        Ok(Self {
            changes,
            group_changes: Vec::new(),
            exchanges,
        })
    }

    /// Changed slots in channel order. Group labels have a separate preview.
    #[must_use]
    pub fn changes(&self) -> &[ChannelChange] {
        &self.changes
    }

    /// Changed memory-group labels in group-number order.
    #[must_use]
    pub fn group_changes(&self) -> &[GroupNameChange] {
        &self.group_changes
    }

    /// Whether applying this plan performs no radio I/O.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }

    /// Page numbers in write order, excluding compare-only pages. A flag
    /// page may appear twice when removing and adding slots in the same batch.
    pub fn writes(&self) -> impl Iterator<Item = WritableMcpPage> + '_ {
        self.exchanges
            .iter()
            .filter(|step| step.expected() != step.replacement())
            .map(McpPageExchange::page)
    }

    /// Apply to an offline image after comparing all affected pages.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::StalePage`] on any mismatch and leaves
    /// the complete image unchanged.
    pub fn apply_to_image(&self, image: &mut MemoryImage) -> Result<(), ChannelPlanError> {
        check_pages(&self.exchanges, image)?;
        let (pages, _) = image.as_raw_mut().as_chunks_mut::<PAGE_SIZE>();
        for step in &self.exchanges {
            let page = pages
                .get_mut(usize::from(step.page().as_raw()))
                .unwrap_or_else(|| unreachable!("validated page in a complete memory image"));
            *page = *step.replacement();
        }
        Ok(())
    }
}

fn channel_pages(number: RegularChannel) -> [WritableMcpPage; 3] {
    [
        (CHANNEL_FLAGS_START, PAGE_SIZE / FLAG_RECORD_SIZE),
        (CHANNEL_DATA_START, CHANNELS_PER_MEMGROUP),
        (CHANNEL_NAMES_START, NAMES_PER_PAGE),
    ]
    .map(|(start, per_page)| {
        let index = u16::try_from(usize::from(number) / per_page)
            .unwrap_or_else(|_| unreachable!("regular channels fit in u16"));
        WritableMcpPage::new(start + index)
            .unwrap_or_else(|_| unreachable!("regular channel records occupy writable pages"))
    })
}

fn page_bytes(image: &MemoryImage, page: WritableMcpPage) -> &[u8; PAGE_SIZE] {
    let (pages, _) = image.as_raw().as_chunks::<PAGE_SIZE>();
    pages
        .get(usize::from(page.as_raw()))
        .unwrap_or_else(|| unreachable!("validated page in a complete memory image"))
}

fn exchange(page: WritableMcpPage, before: &MemoryImage, after: &MemoryImage) -> McpPageExchange {
    McpPageExchange::new(page, *page_bytes(before, page), *page_bytes(after, page))
}

fn check_pages(steps: &[McpPageExchange], image: &MemoryImage) -> Result<(), ChannelPlanError> {
    let mut checked = BTreeSet::new();
    for step in steps {
        if checked.insert(step.page()) && step.expected() != page_bytes(image, step.page()) {
            return Err(ChannelPlanError::StalePage(step.page()));
        }
    }
    Ok(())
}
