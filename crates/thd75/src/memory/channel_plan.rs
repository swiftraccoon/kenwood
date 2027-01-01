//! Adding, changing, moving and deleting channels, and naming groups.
//!
//! A [`ChannelPlan`] is made from a copy of the memory and shows what will
//! change. Then it writes the changes to the copy or to the radio:
//!
//! ```rust,no_run
//! use kenwood_thd75::{ChannelDisplayName, Radio, RegularChannel};
//! use kenwood_thd75::memory::channel_plan::ChannelPlan;
//! use kenwood_transport::Transport;
//!
//! # async fn rename<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//! let mut image = radio.read_memory_image().await?;
//! let channel = image.channels().get(RegularChannel::new(42)?)?;
//! let renamed = channel.with_name(ChannelDisplayName::new("LOCAL")?);
//!
//! let plan = ChannelPlan::edit(&image, &renamed)?;
//! for change in plan.changes() {
//!     println!("{} -> {}", change.before().name(), change.after().name());
//! }
//! let receipt = plan.apply(radio).await?;
//! plan.apply_to_image(&mut image)?;
//!
//! // This takes the change back.
//! let written = receipt.rollback(radio).await?;
//! # Ok(())
//! # }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | add a channel | [`ChannelDraft::new`], [`ChannelPlan::create`] |
//! | change a channel | [`ChannelDraft::from_entry`], [`ChannelPlan::edit`] |
//! | add or change channels with words such as `shift=minus` | [`ChannelFields`] |
//! | do any of this with words such as `copy 42 43` | [`ChannelOperation`] |
//! | copy or delete | [`ChannelPlan::copy`], [`ChannelPlan::delete`], [`ChannelPlan::delete_many`] |
//! | move, swap or sort | [`ChannelPlan::reorder`], [`ChannelPlan::sort`] |
//! | remove duplicates | [`ChannelAccess::duplicate_groups`](super::ChannelAccess::duplicate_groups), [`ChannelPlan::resolve_duplicates`] |
//! | take channels from a backup | [`ChannelPlan::restore`] |
//! | name groups | [`ChannelPlan::rename_groups`], [`ChannelPlan::restore_groups`] |
//! | add or correct repeaters from a list | [`RepeaterBook`](super::repeaterbook::RepeaterBook) |
//!
//! # How a plan is written
//!
//! The radio keeps the flag, the settings and the name of a channel in three
//! pages of 256 bytes, which hold other channels too. A plan therefore writes
//! whole pages:
//!
//! 1. It compares all pages of its channels with the radio, also those of
//!    chosen channels that stay the same. If one differs from the image that
//!    the plan was made from, it writes nothing.
//!    [`MemoryImage::refresh_channel_pages`] brings an older image up to date.
//! 2. It marks channels that are moved or deleted as empty, writes settings and
//!    names, and writes the new flags last.
//! 3. It reads each page again after writing it.
//!
//! The radio cannot take all pages at once, so an error can leave a part of the
//! changes. [`ChannelWriteFailure::recovery`] finds the way back.
//! [`ChannelPlan::apply_journaled`] keeps a file, for the case that the program
//! ends in between. Keep the image from before the change until all is done.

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
mod fields;
mod operation;
mod transfer;
pub use draft::ChannelDraft;
pub use fields::{ChannelFieldError, ChannelFields, ChannelKey, unescape_word};
pub use operation::{ChannelEdit, ChannelEditError, ChannelOperation, ChannelOperationError};
pub use transfer::{ChannelProgramError, ChannelReceipt, ChannelWriteFailure};

#[cfg(test)]
mod tests;

/// Why a change of channels cannot be planned, or not made in an image.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChannelPlanError {
    /// A channel or a name is malformed.
    #[error(transparent)]
    Memory(#[from] MemoryError),
    /// The place of a new, copied or moved channel is in use.
    #[error("channel {0} is already programmed")]
    Occupied(RegularChannel),
    /// There is no channel under this number.
    #[error("channel {0} is empty")]
    Empty(RegularChannel),
    /// The new entry of a channel is empty. To delete it, use
    /// [`ChannelPlan::delete`].
    #[error("the new channel {0} is empty; delete it instead")]
    EmptyReplacement(RegularChannel),
    /// [`ChannelFields::create`] lacks a setting that a new channel needs.
    #[error("the new channel {channel} needs {key} ({})", key.accepts())]
    MissingField {
        /// Number of the new channel.
        channel: RegularChannel,
        /// The setting.
        key: ChannelKey,
    },
    /// [`ChannelFields::edit`] has `shift` without `offset` for a channel with an
    /// odd split. Such a channel has a transmit frequency instead of an offset.
    #[error("channel {0} has its own transmit frequency, so shift needs offset")]
    OffsetRequired(RegularChannel),
    /// [`ChannelFields::edit`] has `shift`, `offset` or `tx` without `reverse` for
    /// a channel with reverse on. These settings describe a channel without
    /// reverse.
    #[error("channel {0} has reverse on, so shift, offset and tx need reverse")]
    ReverseRequired(RegularChannel),
    /// The same channel is named twice.
    #[error("channel {0} appears twice in the selection")]
    RepeatedChannel(RegularChannel),
    /// The same group is named twice.
    #[error("group {0} appears twice in the selection")]
    RepeatedGroup(MemoryGroup),
    /// [`ChannelPlan::resolve_duplicates`] has no channel to remove.
    #[error("select at least one duplicate channel to remove")]
    NoDuplicatesSelected,
    /// A channel to remove differs in receive frequency or mode from the one to
    /// keep.
    #[error("channel {remove} differs in frequency or mode from channel {keep}")]
    NotDuplicate {
        /// The channel to keep.
        keep: RegularChannel,
        /// The channel that is no duplicate of it.
        remove: RegularChannel,
    },
    /// A page of the plan has changed since the plan was made.
    #[error("memory page 0x{0:04X} has changed since the plan was made; read the memory again")]
    StalePage(WritableMcpPage),
}

/// Changes of channels or names of groups. The [module](self) shows how to use
/// one.
///
/// A plan has its own copy of the pages that it changes, so it stays the same
/// when the image changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlan {
    changes: Vec<ChannelChange>,
    group_changes: Vec<GroupNameChange>,
    exchanges: Vec<McpPageExchange>,
}

impl ChannelPlan {
    /// Adds a channel under a number that is empty.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Occupied`] if the number is in use,
    /// [`ChannelPlanError::EmptyReplacement`] if `entry` is empty and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Replaces a channel in use, as [`edit_many`](Self::edit_many) does for
    /// several.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under this number,
    /// [`ChannelPlanError::EmptyReplacement`] if `entry` is empty and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
    pub fn edit(current: &MemoryImage, entry: &ChannelEntry) -> Result<Self, ChannelPlanError> {
        Self::edit_many(current, std::slice::from_ref(entry))
    }

    /// Deletes a channel.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under this number,
    /// [`ChannelPlanError::Memory`] for a malformed one.
    pub fn delete(current: &MemoryImage, number: RegularChannel) -> Result<Self, ChannelPlanError> {
        Self::delete_many(current, &[number])
    }

    /// Copies a channel to an empty number, with its group and scan lockout.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if `source` is empty,
    /// [`ChannelPlanError::Occupied`] if `destination` is in use and
    /// [`ChannelPlanError::Memory`] for a malformed channel.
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

    /// Takes the channels `selected` from `backup`, byte for byte. A channel that
    /// is empty there is deleted. A number that comes twice counts once.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Memory`] if one of them is malformed in either image.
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

    /// Puts the pages in the order in which they are written. With `moving`, every
    /// channel that changes is marked as empty first.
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
        // Moved and deleted channels become empty before their settings change,
        // and the new flags come last.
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

    /// The channels that change, by number.
    #[must_use]
    pub fn changes(&self) -> &[ChannelChange] {
        &self.changes
    }

    /// The groups whose names change, by number.
    #[must_use]
    pub fn group_changes(&self) -> &[GroupNameChange] {
        &self.group_changes
    }

    /// Whether nothing changes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }

    /// The pages that will be written, in this order. A page of flags comes twice
    /// if channels on it are emptied first.
    pub fn writes(&self) -> impl Iterator<Item = WritableMcpPage> + '_ {
        self.exchanges
            .iter()
            .filter(|step| step.expected() != step.replacement())
            .map(McpPageExchange::page)
    }

    /// Makes the changes in an image.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::StalePage`] if a page of the plan differs there from the
    /// image that the plan was made from. The image then stays as it is.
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

/// The pages of the flag, the settings and the name of a channel.
pub(crate) fn channel_pages(number: RegularChannel) -> [WritableMcpPage; 3] {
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
