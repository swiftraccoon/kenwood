//! Regular-channel snapshots and immutable, serial-bound previews.

use std::sync::Arc;

use kenwood_thd75::Radio;
use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::memory::channel_plan::{ChannelPlan, ChannelProgramError, ChannelReceipt};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::recovery::{RecoveryError, RecoveryJournal};
use kenwood_thd75::types::{MemoryGroup, RegularChannel, SerialNumber};
use kenwood_transport::Transport;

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

/// A proposed change to one regular slot. An empty side denotes an unused slot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryDifference {
    /// Regular channel number, 0 through 999.
    pub number: u16,
    /// Complete decoded fields required before applying the preview.
    pub before: Option<MemoryForm>,
    /// Complete decoded fields after a successful apply.
    pub after: Option<MemoryForm>,
}

/// Immutable channel records read from one qualified radio. Only channel
/// pages are populated. No file can construct a live snapshot.
#[derive(Debug, uniffi::Object)]
pub struct MemoryBook {
    serial: SerialNumber,
    image: Arc<MemoryImage>,
    undo: Option<Arc<MemoryPreview>>,
}

/// Exact comparisons, replacements and target identity behind the displayed
/// diff. Swift cannot alter the plan after review.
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
    /// List the programmed regular memories in slot order, without I/O.
    ///
    /// # Errors
    ///
    /// Returns a channel error if any slot cannot be decoded.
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

    /// Prepare an empty slot for creation, using the model's defaults.
    ///
    /// # Errors
    ///
    /// Rejects invalid and occupied slots.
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

    /// Validate all visible fields and preview creation or replacement.
    /// Opaque bits of edited channels come from the read snapshot.
    ///
    /// # Errors
    ///
    /// Rejects bad fields, creating over a channel, editing an empty slot
    /// and unchanged values. No radio I/O occurs.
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

    /// Preview copying a programmed memory to an empty slot.
    ///
    /// # Errors
    ///
    /// Rejects an empty source, occupied destination or invalid slot.
    pub fn preview_copy(
        &self,
        source: u16,
        destination: u16,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let source = RegularChannel::new(source).map_err(invalid)?;
        let destination = RegularChannel::new(destination).map_err(invalid)?;
        self.preview(ChannelPlan::copy(&self.image, source, destination).map_err(invalid)?)
    }

    /// Preview erasing one regular memory.
    ///
    /// # Errors
    ///
    /// Rejects invalid, empty or undecodable slots.
    pub fn preview_delete(&self, number: u16) -> Result<Arc<MemoryPreview>, AutomationError> {
        let slot = RegularChannel::new(number).map_err(invalid)?;
        self.preview(ChannelPlan::delete(&self.image, slot).map_err(invalid)?)
    }

    /// Return the reverse preview for the preceding verified apply, if present.
    #[must_use]
    pub fn rollback_preview(&self) -> Option<Arc<MemoryPreview>> {
        self.undo.clone()
    }
}

#[uniffi::export]
impl MemoryPreview {
    /// Return slot changes in channel order, reversing both sides for rollback.
    ///
    /// # Errors
    ///
    /// Returns a channel error if a stored record cannot be displayed.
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

    /// Number of page writes after comparison, counting repeated flag pages.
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
                .map_err(invalid)?;
            (Arc::new(image), None)
        };
        Ok(Arc::new(MemoryBook {
            serial,
            image,
            undo,
        }))
    }
}
