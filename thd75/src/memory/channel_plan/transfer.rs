//! Live programming and explicit reversal of verified or interrupted changes.

use std::collections::BTreeMap;

use kenwood_transport::Transport;

use crate::radio::programming::{McpPageExchange, McpPageExchangeError, PageSequence};
use crate::recovery::{
    Action, Record, RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome,
};
use crate::types::{MemoryGroup, RegularChannel, SerialInformation};
use crate::{Error, Radio, WritableMcpPage};

use super::{ChannelPlan, ChannelPlanError, MemoryImage, PAGE_SIZE, channel_pages, check_pages};

impl MemoryImage {
    /// Refresh the complete flag, record and name pages for the selected
    /// slots, including their neighbors on those pages. All other pages
    /// remain unchanged. Pass every affected slot when inspecting a partial
    /// change with [`ChannelWriteFailure::recovery`].
    ///
    /// An empty list performs no I/O. Otherwise one sparse read follows
    /// the model, firmware and serial checks. Errors or cancellation leave
    /// the image intact. If interrupted during MCP, follow
    /// [`Radio::recover_from_interrupted_mcp`] before resuming use.
    ///
    /// # Errors
    ///
    /// Propagates identity errors, [`Error::McpUnsupportedSchemaTarget`]
    /// and [`Radio::read_sparse_memory_pages`] failures.
    pub async fn refresh_channel_pages<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        selected: &[RegularChannel],
    ) -> Result<(), Error> {
        self.refresh_channel_and_group_pages(radio, selected, &[])
            .await
    }

    /// Refresh each complete group-name page containing a selected label.
    /// Use every selected group before inspecting an interrupted rename.
    /// Empty selections, cancellation and identity checks follow
    /// [`Self::refresh_channel_pages`].
    ///
    /// # Errors
    ///
    /// Propagates identity and sparse-read errors without modifying the image.
    pub async fn refresh_group_pages<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        selected: &[MemoryGroup],
    ) -> Result<(), Error> {
        self.refresh_channel_and_group_pages(radio, &[], selected)
            .await
    }

    /// Refresh selected slots and group labels in one sparse MCP session.
    /// Includes all neighbors sharing those pages. Empty selections perform
    /// no radio I/O. Cancellation leaves the image untouched.
    ///
    /// # Errors
    ///
    /// Returns identity, firmware and sparse-read errors as in
    /// [`Self::refresh_channel_pages`].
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
        let _identity = verify_radio(radio).await?;
        let fresh = radio.read_sparse_memory_pages(&pages).await?;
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

/// A live channel change or rollback could not complete.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelProgramError {
    /// The model, firmware or serial check failed before programming.
    #[error(transparent)]
    Radio(#[from] Error),
    /// The radio's serial number or model code differs from the receipt.
    #[error("channel receipt belongs to a different radio")]
    DifferentRadio,
    /// The MCP exchange failed. Inspect the source for progress and cleanup.
    #[error(transparent)]
    Exchange(#[from] Box<ChannelWriteFailure>),
}

/// The failed page exchange and the possible states before and after its
/// last write. See [`Self::recovery`] for explicit rollback after inspection.
#[derive(Debug, thiserror::Error)]
#[error("{source}")]
pub struct ChannelWriteFailure {
    #[source]
    source: McpPageExchangeError,
    recovery: Vec<ChannelReceipt>,
}

impl ChannelWriteFailure {
    /// The original exchange failure, including possible writes and cleanup.
    #[must_use]
    pub const fn exchange(&self) -> &McpPageExchangeError {
        &self.source
    }

    /// Select a rollback from a fresh image of the same radio, without I/O.
    ///
    /// Restore the radio's protocol state before obtaining the image. The
    /// last attempted write may or may not have reached the radio. Earlier
    /// writes were verified. If rollback itself failed, the returned receipt
    /// covers only the remaining restoration. No pages are replayed here.
    /// Returns `None` if the failure occurred before any possible write.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::StalePage`] if the affected pages match
    /// neither complete state, including any torn write or neighboring edit.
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

/// Verified page writes and the complete guarded steps back to the original
/// image. The receipt checks the same serial and model before rollback.
/// Dropping it leaves the radio unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "keep the receipt until the channel change no longer needs rollback"]
pub struct ChannelReceipt {
    identity: Option<SerialInformation>,
    undo: Vec<McpPageExchange>,
    written: Vec<WritableMcpPage>,
}

impl ChannelReceipt {
    /// Page writes reflected in the current state, including repeated flag
    /// pages. For a recovered receipt this omits changes already undone.
    #[must_use]
    pub fn written_pages(&self) -> &[WritableMcpPage] {
        &self.written
    }

    /// Restore original bytes in reverse write order. Check the radio and
    /// compare all covered pages again before the first write. Read back each
    /// replacement and return the verified page sequence. An empty receipt
    /// performs no I/O. Cancellation has the same consequences as [`ChannelPlan::apply`].
    ///
    /// # Errors
    ///
    /// [`ChannelProgramError::DifferentRadio`] rejects an identity mismatch
    /// before MCP. Other failures follow [`ChannelPlan::apply`].
    pub async fn rollback<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<Vec<WritableMcpPage>, ChannelProgramError> {
        if self.written.is_empty() {
            return Ok(Vec::new());
        }
        let identity = verify_radio(radio).await?;
        if self.identity.as_ref() != Some(&identity) {
            return Err(ChannelProgramError::DifferentRadio);
        }
        execute(radio, &identity, &self.undo, Direction::Rollback, None).await
    }
}

impl ChannelPlan {
    /// Check model and firmware, retain the serial identity, compare every
    /// selected slot's or group's complete pages and verify each changed page by reading
    /// it back. An empty plan returns an empty receipt without radio I/O.
    ///
    /// The initial image must come from the intended radio. A raw image
    /// alone carries no CAT serial proof. Keep the original image and await
    /// completion. Cancelling an in-flight MCP session can leave partial
    /// changes without a receipt. Follow [`Radio::recover_from_interrupted_mcp`]
    /// and inspect a fresh image before planning any further changes.
    ///
    /// # Errors
    ///
    /// [`ChannelProgramError::Radio`] reports preflight errors.
    /// [`ChannelProgramError::Exchange`] retains the compare, write, readback
    /// and cleanup failures of [`Radio::compare_exchange_memory_pages`].
    /// A stale comparison prevents every write. After a partial write use
    /// [`ChannelWriteFailure::recovery`] with a fresh image. There is no
    /// automatic retry or rollback.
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
        let identity = verify_radio(radio).await?;
        self.apply_verified(radio, identity, None).await
    }

    /// Run [`Self::apply`] with a restart journal. Saves the verified
    /// radio identity, complete original pages and ordered replacements
    /// before entering MCP. Only a second sync after every live comparison
    /// enables page writes and future recovery. An empty plan creates no journal.
    ///
    /// Use [`RecoveryJournal::recover`] to reverse the change or
    /// [`RecoveryJournal::discard`] to accept the new settings.
    ///
    /// # Errors
    ///
    /// An existing file returns [`RecoveryError::Pending`] before radio
    /// I/O. Storage errors prevent programming. A failed compare with
    /// no possible writes removes the journal. Cancellation or any
    /// possible write retains it for explicit inspection and recovery.
    pub async fn apply_journaled<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        journal: &RecoveryJournal,
    ) -> Result<ChannelReceipt, RecoveryError> {
        journal.ensure_available(RecoveryKind::Channels)?;
        if self.exchanges.is_empty() {
            return Ok(self.apply(radio).await?);
        }
        let identity = verify_radio(radio)
            .await
            .map_err(ChannelProgramError::Radio)?;
        let lock = journal.create(&Record {
            identity: identity.clone(),
            action: Action::Channels(self.exchanges.clone()),
        })?;
        let result = self.apply_verified(radio, identity, Some(&lock)).await;
        if let Err(ChannelProgramError::Exchange(failure)) = &result
            && failure.exchange().possibly_written_pages().is_empty()
        {
            journal.remove()?;
        }
        Ok(result?)
    }

    async fn apply_verified<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        identity: SerialInformation,
        journal: Option<&std::fs::File>,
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
    pub(crate) async fn recover_channels(
        &mut self,
        identity: &SerialInformation,
        steps: &[McpPageExchange],
    ) -> Result<RecoveryOutcome, RecoveryError> {
        let actual = verify_radio(self)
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
            .read_sparse_memory_pages(&pages)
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

async fn verify_radio<T: Transport>(radio: &mut Radio<T>) -> Result<SerialInformation, Error> {
    radio.verify_mcp_schema_target().await?;
    radio.get_serial_information().await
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
    journal: Option<&std::fs::File>,
) -> Result<Vec<WritableMcpPage>, ChannelProgramError> {
    radio
        .compare_exchange_with_journal(steps, PageSequence::ChannelFlags, journal)
        .await
        .map_err(|source| {
            let count = source.possibly_written_pages().len();
            let mut recovery = Vec::new();
            if count != 0 {
                recovery.push(remaining(identity, steps, direction, count));
                // Cleanup-only failures follow a successful final readback.
                if !matches!(source, McpPageExchangeError::Cleanup { .. }) {
                    recovery.push(remaining(identity, steps, direction, count - 1));
                }
            }
            ChannelProgramError::Exchange(Box::new(ChannelWriteFailure { source, recovery }))
        })
}

/// Reconstruct the exact state following a prefix of attempted writes.
/// Unchanged and untouched pages stay in the compare set even if the
/// remaining restoration writes only one of the three channel records.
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
