//! The memories of a radio, and changes that a user sees before they are
//! written.
//!
//! [`AutomationController::program_memories`](crate::AutomationController::program_memories)
//! reads a [`MemoryBook`]. Its `preview` methods make a [`MemoryPreview`]
//! without the radio, and the same call writes it.

use std::sync::Arc;

use kenwood_thd75::Radio;
use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::memory::channel_plan::{ChannelPlan, ChannelProgramError, ChannelReceipt};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::recovery::{RecoveryError, RecoveryJournal};
use kenwood_thd75::types::{MemoryGroup, RegularChannel, SerialNumber};
use kenwood_transport::Transport;

use crate::early_end::TransferError;
use crate::{AutomationError, PendingChange};

mod batch;
mod form;
mod import;
pub use batch::{GroupLabel, GroupLabelDifference, MemoryBatch, MemoryMove, MemoryOrder};
pub use import::{
    DirectoryCorrection, DirectoryDifference, DirectoryFields, DirectoryPlacement, DirectoryRow,
    RepeaterDirectory,
};
#[cfg(test)]
mod tests;
pub use form::{MemoryChoice, MemoryField, MemoryForm, MemorySelection, memory_choices};

/// A change of one memory. `None` stands for an empty one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryDifference {
    /// Number of the memory, 0 to 999.
    pub number: u16,
    /// Its content now.
    pub before: Option<MemoryForm>,
    /// Its content after the change.
    pub after: Option<MemoryForm>,
}

/// The memories 0 to 999 and the names of the groups 0 to 29, as read from one
/// radio.
///
/// It does not change: a write returns a new book.
#[derive(Debug, uniffi::Object)]
pub struct MemoryBook {
    serial: SerialNumber,
    image: Arc<MemoryImage>,
    undo: Option<Arc<MemoryPreview>>,
}

/// A change of memories that has not been written.
///
/// It fits only the radio that the book came from, and only while the radio's
/// memories are those of the book.
#[derive(Debug, uniffi::Object)]
pub struct MemoryPreview {
    serial: SerialNumber,
    plan: Arc<ChannelPlan>,
    before: Arc<MemoryImage>,
    after: Arc<MemoryImage>,
    rollback: Option<(ChannelReceipt, Arc<PendingChange>)>,
}

fn invalid(error: impl std::fmt::Display) -> AutomationError {
    AutomationError::ChannelOperation {
        detail: error.to_string(),
    }
}

fn programming_error(error: &ChannelProgramError) -> AutomationError {
    if let Some(ended) = error.ended_early() {
        return ended;
    }
    if let ChannelProgramError::Exchange(failure) = error {
        let count = failure.exchange().possibly_written_pages().len();
        if count != 0 {
            return invalid(format_args!(
                "{error}. Up to {count} page writes started. Inspect a fresh read before another change."
            ));
        }
    }
    invalid(error)
}

impl MemoryBook {
    fn preview(&self, plan: ChannelPlan) -> Result<Arc<MemoryPreview>, AutomationError> {
        if plan.is_empty() {
            return Err(invalid("No channel settings changed."));
        }
        let mut after = self.image.as_ref().clone();
        plan.apply_to_image(&mut after).map_err(invalid)?;
        Ok(Arc::new(MemoryPreview {
            serial: self.serial.clone(),
            plan: Arc::new(plan),
            before: Arc::clone(&self.image),
            after: Arc::new(after),
            rollback: None,
        }))
    }
}

#[uniffi::export]
impl MemoryBook {
    /// Return the memories that are not empty, in the order of their numbers.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if one cannot be decoded.
    pub fn memories(&self) -> Result<Vec<MemoryForm>, AutomationError> {
        let mut rows = Vec::new();
        for number in RegularChannel::all() {
            let entry = self.image.channels().get(number).map_err(invalid)?;
            if let Some(form) = MemoryForm::from_entry(&entry)? {
                rows.push(form);
            }
        }
        Ok(rows)
    }

    /// Return a form for an empty memory. The receive frequency is left empty.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if the memory is not empty or
    /// `number` is over 999.
    pub fn new_memory(&self, number: u16) -> Result<MemoryForm, AutomationError> {
        let slot = RegularChannel::new(number).map_err(invalid)?;
        if self
            .image
            .channels()
            .get(slot)
            .map_err(invalid)?
            .is_programmed()
        {
            return Err(invalid("Choose an empty memory."));
        }
        MemoryForm::new(slot)
    }

    /// Preview a filled form: a new memory with `create`, else a changed one.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if a field is wrong, nothing
    /// would change, the memory is not empty with `create`, or is empty without it.
    pub fn preview_memory(
        &self,
        candidate: &MemoryForm,
        create: bool,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let entry = candidate.entry()?;
        let plan = if create {
            ChannelPlan::create(&self.image, &entry)
        } else {
            ChannelPlan::edit(&self.image, &entry)
        };
        self.preview(plan.map_err(invalid)?)
    }

    /// Preview a copy of a memory into an empty one.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if `source` is empty,
    /// `destination` is not, or one of them is over 999.
    pub fn preview_copy(
        &self,
        source: u16,
        destination: u16,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let source = RegularChannel::new(source).map_err(invalid)?;
        let destination = RegularChannel::new(destination).map_err(invalid)?;
        self.preview(ChannelPlan::copy(&self.image, source, destination).map_err(invalid)?)
    }

    /// Preview the deletion of a memory.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if the memory is empty or
    /// `number` is over 999.
    pub fn preview_delete(&self, number: u16) -> Result<Arc<MemoryPreview>, AutomationError> {
        let slot = RegularChannel::new(number).map_err(invalid)?;
        self.preview(ChannelPlan::delete(&self.image, slot).map_err(invalid)?)
    }

    /// Return the change that undoes the one this book came from.
    ///
    /// `None` for a book that was read, or that an undo returned.
    #[must_use]
    pub fn rollback_preview(&self) -> Option<Arc<MemoryPreview>> {
        self.undo.clone()
    }
}

#[uniffi::export]
impl MemoryPreview {
    /// Return the changed memories, in the order of their numbers.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if one cannot be decoded.
    pub fn differences(&self) -> Result<Vec<MemoryDifference>, AutomationError> {
        self.plan
            .changes()
            .iter()
            .map(|change| {
                let (before, after) = if self.rollback.is_some() {
                    (change.after(), change.before())
                } else {
                    (change.before(), change.after())
                };
                Ok(MemoryDifference {
                    number: before.number().as_raw(),
                    before: MemoryForm::from_entry(before)?,
                    after: MemoryForm::from_entry(after)?,
                })
            })
            .collect()
    }

    /// Return how many times a memory page is written. A page with the marks of
    /// several memories can count more than once.
    #[must_use]
    pub fn write_count(&self) -> u32 {
        u32::try_from(self.plan.writes().count())
            .unwrap_or_else(|_| unreachable!("bounded by channel pages"))
    }
}

#[derive(Debug)]
pub(crate) struct MemoryRequest {
    serial: SerialNumber,
    preview: Option<Arc<MemoryPreview>>,
}

impl MemoryRequest {
    pub(crate) fn checked(
        serial: &str,
        preview: Option<Arc<MemoryPreview>>,
    ) -> Result<Self, AutomationError> {
        let serial = SerialNumber::new(serial).map_err(invalid)?;
        if preview
            .as_ref()
            .is_some_and(|change| change.serial != serial)
        {
            return Err(invalid("The preview belongs to another TH-D75."));
        }
        Ok(Self { serial, preview })
    }

    pub(crate) const fn only_reads(&self) -> bool {
        self.preview.is_none()
    }

    pub(crate) async fn execute<T: Transport>(
        self,
        radio: &mut Radio<T>,
        journal: &RecoveryJournal,
    ) -> Result<Arc<MemoryBook>, AutomationError> {
        let (serial, _) = radio
            .get_serial_information()
            .await
            .map_err(invalid)?
            .into_parts();
        if serial != self.serial {
            return Err(invalid(
                "The connected TH-D75 changed. Reconnect and read memories.",
            ));
        }
        let (image, undo) = if let Some(change) = self.preview {
            let undo = if let Some((receipt, ticket)) = &change.rollback {
                ticket.verify(journal)?;
                let _pages = receipt
                    .rollback(radio)
                    .await
                    .map_err(|error| programming_error(&error))?;
                let _discarded = ticket.discard()?;
                None
            } else {
                let receipt = change.plan.apply_journaled(radio, journal).await.map_err(
                    |error| match error {
                        RecoveryError::Channels(detail) => programming_error(&detail),
                        other => crate::changes::failure(other),
                    },
                )?;
                let ticket = PendingChange::inspect(journal)?
                    .ok_or_else(|| invalid("Verified change has no recovery file."))?;
                Some(Arc::new(MemoryPreview {
                    serial: serial.clone(),
                    plan: Arc::clone(&change.plan),
                    before: Arc::clone(&change.after),
                    after: Arc::clone(&change.before),
                    rollback: Some((receipt, ticket)),
                }))
            };
            (Arc::clone(&change.after), undo)
        } else {
            let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE]).map_err(invalid)?;
            let slots: Vec<_> = RegularChannel::all().collect();
            let groups: Vec<_> = MemoryGroup::all().collect();
            image
                .refresh_channel_and_group_pages(radio, &slots, &groups)
                .await
                .map_err(|error| error.ended_early().unwrap_or_else(|| invalid(error)))?;
            (Arc::new(image), None)
        };
        Ok(Arc::new(MemoryBook {
            serial,
            image,
            undo,
        }))
    }
}
