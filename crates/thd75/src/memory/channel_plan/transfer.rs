//! Writing a plan to a radio, and taking it back.

use std::collections::BTreeMap;

use durable_file::LockedFile;
use kenwood_transport::Transport;

use crate::radio::programming::{McpPageExchange, McpPageExchangeError, PageSequence};
use crate::recovery::{
    Action, Record, RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome,
};
use crate::types::{MemoryGroup, RegularChannel, SerialInformation};
use crate::{Error, McpPage, Radio, WritableMcpPage};

use super::{ChannelPlan, ChannelPlanError, MemoryImage, PAGE_SIZE, channel_pages, check_pages};

impl MemoryImage {
    /// Reads the pages of the channels `selected` from the radio into this image,
    /// so that a plan made from it fits the radio.
    ///
    /// The pages hold other channels too, which are then also up to date. The rest
    /// of the image stays as it is, and an empty list reads nothing.
    ///
    /// # Errors
    ///
    /// [`Error::MemoryLayoutUnknown`] for a firmware without this layout, and the
    /// errors of [`Radio::read_memory_pages`]. The image then stays as it is.
    ///
    /// If the future is dropped, call [`Radio::recover_from_interrupted_mcp`]
    /// before anything else.
    pub async fn refresh_channel_pages<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        selected: &[RegularChannel],
    ) -> Result<(), Error> {
        self.refresh_channel_and_group_pages(radio, selected, &[])
            .await
    }

    /// Reads the pages with the names of the groups `selected` from the radio into
    /// this image, as [`refresh_channel_pages`](Self::refresh_channel_pages) does
    /// with channels.
    ///
    /// # Errors
    ///
    /// As for [`refresh_channel_pages`](Self::refresh_channel_pages).
    pub async fn refresh_group_pages<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        selected: &[MemoryGroup],
    ) -> Result<(), Error> {
        self.refresh_channel_and_group_pages(radio, &[], selected)
            .await
    }

    /// Does [`refresh_channel_pages`](Self::refresh_channel_pages) and
    /// [`refresh_group_pages`](Self::refresh_group_pages) in one visit to
    /// programming mode.
    ///
    /// # Errors
    ///
    /// As for [`refresh_channel_pages`](Self::refresh_channel_pages).
    pub async fn refresh_channel_and_group_pages<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        selected: &[RegularChannel],
        groups: &[MemoryGroup],
    ) -> Result<(), Error> {
        let pages = selected
            .iter()
            .copied()
            .flat_map(channel_pages)
            .chain(groups.iter().copied().map(super::batch::group_page))
            .map(WritableMcpPage::page)
            .collect::<Vec<_>>();
        if pages.is_empty() {
            return Ok(());
        }
        self.refresh_pages(radio, &pages, |_, _| {}).await
    }

    /// Reads `pages` from the radio into this image, and calls `on_progress` as
    /// [`Radio::read_memory_pages_with_progress`] does.
    ///
    /// It checks before that this crate knows the memory layout of the radio, and
    /// reads the serial number. After an error the image is as it was.
    pub(crate) async fn refresh_pages<T, F>(
        &mut self,
        radio: &mut Radio<T>,
        pages: &[McpPage],
        on_progress: F,
    ) -> Result<(), Error>
    where
        T: Transport,
        F: FnMut(u16, u16),
    {
        let _identity = radio.verify_mcp_radio().await?;
        let fresh = radio
            .read_memory_pages_with_progress(pages, on_progress)
            .await?;
        let (destination, _) = self.as_raw_mut().as_chunks_mut::<PAGE_SIZE>();
        for (page, data) in fresh {
            let bytes = destination
                .get_mut(usize::from(page.as_raw()))
                .unwrap_or_else(|| unreachable!("validated page in a complete memory image"));
            *bytes = data;
        }
        Ok(())
    }
}

/// Why a plan was not written, or not taken back.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelProgramError {
    /// The radio did not answer who it is, or it has another firmware. Nothing was
    /// written.
    #[error(transparent)]
    Radio(#[from] Error),
    /// The radio has another serial number or model code than the one that the
    /// receipt is from. Nothing was written.
    #[error("the change was made on another radio")]
    DifferentRadio,
    /// Comparing or writing the pages failed.
    #[error(transparent)]
    Exchange(#[from] Box<ChannelWriteFailure>),
}

/// An error while pages were compared or written.
///
/// [`exchange`](Self::exchange) says what happened,
/// [`recovery`](Self::recovery) finds the way back.
#[derive(Debug, thiserror::Error)]
#[error("{source}")]
pub struct ChannelWriteFailure {
    #[source]
    source: McpPageExchangeError,
    recovery: Vec<ChannelReceipt>,
}

impl ChannelWriteFailure {
    /// The error, with the pages that may have been written.
    #[must_use]
    pub const fn exchange(&self) -> &McpPageExchangeError {
        &self.source
    }

    /// Compares an image that was read after the error with what the radio can have
    /// now, and returns the receipt that takes the changes back. `None` means that
    /// nothing was written.
    ///
    /// First bring the connection to the same radio back and read all channels and
    /// groups of the plan with [`MemoryImage::refresh_channel_and_group_pages`].
    /// Every write before the last one was checked; the last one may have arrived
    /// or not. After a failed rollback the receipt holds the rest of it. This
    /// method itself sends nothing.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::StalePage`] if a page is neither as before nor as after
    /// the last write, because it was written in part or changed since.
    pub fn recovery(
        &self,
        fresh: &MemoryImage,
    ) -> Result<Option<&ChannelReceipt>, ChannelPlanError> {
        let mut mismatch = None;
        for receipt in &self.recovery {
            match check_pages(&receipt.undo, fresh) {
                Ok(()) => return Ok(Some(receipt)),
                Err(error) => mismatch = Some(error),
            }
        }
        mismatch.map_or(Ok(None), Err)
    }
}

/// What a plan wrote, and the way back.
///
/// Keep it until you are sure of the change. Dropping it changes nothing in the
/// radio.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "keep the receipt until the channel change no longer needs rollback"]
pub struct ChannelReceipt {
    identity: Option<SerialInformation>,
    undo: Vec<McpPageExchange>,
    written: Vec<WritableMcpPage>,
}

impl ChannelReceipt {
    /// The written pages, in this order. A page of flags can come twice. After a
    /// failed rollback, those that were taken back already are missing.
    #[must_use]
    pub fn written_pages(&self) -> &[WritableMcpPage] {
        &self.written
    }

    /// Restores the old pages, the last written one first, and returns them.
    ///
    /// The radio must have the same serial number and model code, and all pages of
    /// the plan must still be as the plan left them. Both are checked before the
    /// first write, and each page is read again after it. A receipt without pages
    /// sends nothing.
    ///
    /// # Errors
    ///
    /// [`ChannelProgramError::DifferentRadio`] for another radio. Otherwise as for
    /// [`ChannelPlan::apply`].
    pub async fn rollback<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<Vec<WritableMcpPage>, ChannelProgramError> {
        if self.written.is_empty() {
            return Ok(Vec::new());
        }
        let identity = radio.verify_mcp_radio().await?;
        if self.identity.as_ref() != Some(&identity) {
            return Err(ChannelProgramError::DifferentRadio);
        }
        execute(radio, &identity, &self.undo, Direction::Rollback, None).await
    }
}

impl ChannelPlan {
    /// Writes the changes to the radio and returns the receipt that can take them
    /// back. The [module](super) says how. A plan without changes sends nothing.
    ///
    /// The plan must come from an image of this radio. An image does not say from
    /// which one it is.
    ///
    /// # Errors
    ///
    /// [`ChannelProgramError::Radio`] for a radio or firmware without this layout.
    /// [`ChannelProgramError::Exchange`] if a page differs from the image, in which
    /// case nothing is written, or if a write fails, which can leave a part of the
    /// changes. Nothing is repeated or taken back by itself; use
    /// [`ChannelWriteFailure::recovery`].
    ///
    /// If the future is dropped, a part of the changes can be in the radio too.
    /// Call [`Radio::recover_from_interrupted_mcp`] and read the channels again
    /// before you make another plan.
    pub async fn apply<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<ChannelReceipt, ChannelProgramError> {
        if self.exchanges.is_empty() {
            return Ok(ChannelReceipt {
                identity: None,
                undo: Vec::new(),
                written: Vec::new(),
            });
        }
        let identity = radio.verify_mcp_radio().await?;
        self.apply_verified(radio, identity, None).await
    }

    /// Does [`apply`](Self::apply) with a file that allows the way back even after
    /// the program has ended.
    ///
    /// The file holds the serial number of the radio and the old and new pages. It
    /// is synced before the radio enters programming mode, and a second time when
    /// all pages have been compared; only then the first page is written.
    /// [`RecoveryJournal::recover`] takes the change back,
    /// [`RecoveryJournal::discard`] keeps it. A plan without changes makes no file.
    ///
    /// # Errors
    ///
    /// [`RecoveryError::Pending`] if there is a file already; nothing is sent then.
    /// If the change fails before the first write, the file is removed again, or
    /// the error is [`RecoveryError::ChangeAndCleanup`]. After any write that may
    /// have arrived, and if the future is dropped, it stays.
    pub async fn apply_journaled<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        journal: &RecoveryJournal,
    ) -> Result<ChannelReceipt, RecoveryError> {
        journal.ensure_available(RecoveryKind::Channels)?;
        if self.exchanges.is_empty() {
            return Ok(self.apply(radio).await?);
        }
        let identity = radio
            .verify_mcp_radio()
            .await
            .map_err(ChannelProgramError::Radio)?;
        let lock = journal.create(&Record {
            identity: identity.clone(),
            action: Action::Channels(self.exchanges.clone()),
        })?;
        match self.apply_verified(radio, identity, Some(&lock)).await {
            Err(ChannelProgramError::Exchange(failure))
                if failure.exchange().possibly_written_pages().is_empty() =>
            {
                Err(journal.remove_after(ChannelProgramError::Exchange(failure).into()))
            }
            result => Ok(result?),
        }
    }

    async fn apply_verified<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        identity: SerialInformation,
        journal: Option<&LockedFile>,
    ) -> Result<ChannelReceipt, ChannelProgramError> {
        let written = execute(radio, &identity, &self.exchanges, Direction::Apply, journal).await?;
        let undo = self.exchanges.iter().rev().map(reverse).collect();
        Ok(ChannelReceipt {
            identity: Some(identity),
            undo,
            written,
        })
    }
}

impl<T: Transport> Radio<T> {
    /// Takes a change of channels or other pages back, whichever of its writes was
    /// the last one.
    pub(crate) async fn recover_pages(
        &mut self,
        identity: &SerialInformation,
        steps: &[McpPageExchange],
    ) -> Result<RecoveryOutcome, RecoveryError> {
        let actual = self
            .verify_mcp_radio()
            .await
            .map_err(ChannelProgramError::Radio)?;
        if &actual != identity {
            return Err(ChannelProgramError::DifferentRadio.into());
        }
        let mut guards = BTreeMap::new();
        for step in steps {
            let _initial = guards
                .entry(step.page().page())
                .or_insert_with(|| step.expected());
        }
        let pages: Vec<_> = guards.keys().copied().collect();
        let observed = self
            .read_memory_pages(&pages)
            .await
            .map_err(ChannelProgramError::Radio)?;
        let matches = |expected: &BTreeMap<_, _>| {
            observed
                .iter()
                .all(|(page, bytes)| expected.get(page) == Some(&bytes))
        };
        if matches(&guards) {
            return Ok(RecoveryOutcome::Unchanged);
        }
        let writes = steps
            .iter()
            .filter(|step| step.expected() != step.replacement());
        for (index, step) in writes.enumerate() {
            let _previous = guards.insert(step.page().page(), step.replacement());
            if matches(&guards) {
                let receipt = remaining(identity, steps, Direction::Apply, index + 1);
                let _pages = receipt.rollback(self).await?;
                return Ok(RecoveryOutcome::Restored);
            }
        }
        Err(RecoveryError::Stale)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Apply,
    Rollback,
}

const fn reverse(step: &McpPageExchange) -> McpPageExchange {
    McpPageExchange::new(step.page(), *step.replacement(), *step.expected())
}

async fn execute<T: Transport>(
    radio: &mut Radio<T>,
    identity: &SerialInformation,
    steps: &[McpPageExchange],
    direction: Direction,
    journal: Option<&LockedFile>,
) -> Result<Vec<WritableMcpPage>, ChannelProgramError> {
    radio
        .compare_exchange_with_journal(steps, PageSequence::ChannelFlags, journal)
        .await
        .map_err(|source| {
            let count = source.possibly_written_pages().len();
            let mut recovery = Vec::new();
            if count != 0 {
                recovery.push(remaining(identity, steps, direction, count));
                // If only the exit failed, the last page has been read again.
                if !matches!(source, McpPageExchangeError::Cleanup { .. }) {
                    recovery.push(remaining(identity, steps, direction, count - 1));
                }
            }
            ChannelProgramError::Exchange(Box::new(ChannelWriteFailure { source, recovery }))
        })
}

/// The receipt after the first `completed` writes. It also has the pages that
/// were not written, so that the rollback compares them.
fn remaining(
    identity: &SerialInformation,
    steps: &[McpPageExchange],
    direction: Direction,
    completed: usize,
) -> ChannelReceipt {
    let mut guards = BTreeMap::new();
    let mut undo = Vec::new();
    let mut writes = 0;
    for step in steps {
        let current = guards.entry(step.page()).or_insert_with(|| step.expected());
        if step.expected() != step.replacement() {
            writes += 1;
            if writes <= completed {
                *current = step.replacement();
                if direction == Direction::Apply {
                    undo.push(reverse(step));
                }
            } else if direction == Direction::Rollback {
                undo.push(step.clone());
            }
        }
    }
    if direction == Direction::Apply {
        undo.reverse();
    }
    let written = undo.iter().rev().map(McpPageExchange::page).collect();
    for step in &undo {
        let _guard = guards.remove(&step.page());
    }
    for (page, bytes) in guards {
        undo.push(McpPageExchange::new(page, *bytes, *bytes));
    }
    ChannelReceipt {
        identity: Some(identity.clone()),
        undo,
        written,
    }
}
