//! Persist a verified VFO preflight before FQ or a saved-mode change.

use super::{
    Band, DirectTuneError, DirectTuneReceipt, DirectVfo, Frequency, Interval, Radio,
    SerialInformation, StepSize, Transport, saved_mode,
};
use crate::protocol::programming::PAGE_SIZE;
use crate::recovery::{
    Action, Record, RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, Tune,
};

impl DirectVfo {
    // Every direct-tune precondition that can vary independently of band,
    // identity and receive frequency. Never interpret these bytes as CAT.
    fn guard(&self) -> [u8; 32] {
        let channel = &self.channel;
        let bits = channel.unidentified_code_bits;
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&channel.transmit_offset_or_frequency.as_hz().to_le_bytes());
        bytes[4..12].copy_from_slice(&channel.ur_call.to_wire_bytes());
        bytes[12..].copy_from_slice(&[
            u8::from(self.data_band),
            u8::from(self.display),
            u8::from(self.other_mode),
            u8::from(channel.receive_step),
            u8::from(channel.transmit_step),
            u8::from(channel.mode),
            u8::from(channel.fine_tuning),
            u8::from(channel.fine_step),
            u8::from(channel.tone_mode),
            u8::from(channel.reverse),
            u8::from(channel.shift),
            channel.tone_code.as_raw(),
            channel.ctcss_code.as_raw(),
            channel.dcs_code.as_raw(),
            u8::from(channel.cross_tone),
            u8::from(channel.digital_squelch),
            channel.digital_squelch_code.as_raw(),
            bits.ctcss_code_bits_7_to_6(),
            u8::from(bits.dcs_code_bit_7()),
            u8::from(bits.digital_squelch_code_bit_7()),
        ]);
        bytes
    }
}

impl DirectTuneReceipt {
    fn record(&self, mode_page: Option<Box<[u8; PAGE_SIZE]>>) -> Record {
        Record {
            identity: self.original.identity.clone(),
            action: Action::DirectTune(Tune {
                band: self.band(),
                original: self.original().receive_frequency,
                target: self.target(),
                guard: self.original.guard(),
                mode_page,
            }),
        }
    }
}

impl Tune {
    pub(crate) fn valid_interval(&self) -> bool {
        let Some(interval) = Interval::at(self.band, self.original) else {
            return false;
        };
        self.original != self.target
            && Interval::at(self.band, self.target) == Some(interval)
            && StepSize::ALL.into_iter().any(|step| {
                interval.supports(step)
                    && self.original.is_aligned_to(step)
                    && self.target.is_aligned_to(step)
            })
            && self.mode_page.as_ref().map_or_else(
                || interval != Interval::Dv223,
                |page| interval == Interval::Dv223 && saved_mode::restoration(**page).is_ok(),
            )
    }
}

impl<T: Transport> Radio<T> {
    /// Run [`Self::direct_tune`] with a restart journal. Saves the complete
    /// checked VFO state before the frequency write. An unchanged target
    /// creates no file. Keep the journal for [`RecoveryJournal::recover`]
    /// or call [`RecoveryJournal::discard`] to keep the tuned frequency.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Pending`] before radio I/O for an existing
    /// file. Storage errors prevent writing. CAT errors and cancellation
    /// after dispatch leave the journal available for explicit recovery.
    pub async fn direct_tune_journaled(
        &mut self,
        band: Band,
        target: Frequency,
        journal: &RecoveryJournal,
    ) -> Result<DirectTuneReceipt, RecoveryError> {
        journal.ensure_available(RecoveryKind::DirectTune)?;
        let receipt = self.plan_direct_tune(band, target).await?;
        if receipt.original().receive_frequency != target {
            let _lock = journal.create(&receipt.record(None))?;
            self.write_direct_vfo(&receipt.original, &receipt.tuned())
                .await?;
        }
        Ok(receipt)
    }

    /// Run [`Self::direct_tune_223`] with the complete original page 7
    /// and VFO saved before the first mode or frequency write. Recovery
    /// accepts the original page or the exact temporary DV selection.
    ///
    /// # Errors
    ///
    /// Storage errors and cancellation follow [`Self::direct_tune_journaled`].
    /// Propagates the USB, battery, mode and readback checks of
    /// [`Self::direct_tune_223`] through [`RecoveryError::DirectTune`].
    pub async fn direct_tune_223_journaled(
        &mut self,
        target: Frequency,
        journal: &RecoveryJournal,
    ) -> Result<DirectTuneReceipt, RecoveryError> {
        journal.ensure_available(RecoveryKind::DirectTune)?;
        let receipt = self.plan_dv_223(target).await?;
        if receipt.original().receive_frequency != target {
            let page = self.read_dv_223_page(&receipt.original).await?;
            let _lock = journal.create(&receipt.record(Some(Box::new(page))))?;
            self.apply_dv_223(&receipt.original, &receipt.tuned(), page)
                .await?;
        }
        Ok(receipt)
    }

    pub(crate) async fn recover_tune(
        &mut self,
        identity: &SerialInformation,
        tune: &Tune,
    ) -> Result<RecoveryOutcome, RecoveryError> {
        let current = self.read_direct_vfo(tune.band).await?;
        let frequency = current.channel.receive_frequency;
        let step = current.channel.receive_step;
        if &current.identity != identity
            || current.guard() != tune.guard
            || (frequency != tune.original && frequency != tune.target)
            || !tune.original.is_aligned_to(step)
            || !tune.target.is_aligned_to(step)
        {
            return Err(DirectTuneError::StaleReceipt.into());
        }
        let mut original = current.clone();
        original.channel.receive_frequency = tune.original;
        if let Some(page) = &tune.mode_page {
            let actual = self.read_dv_223_page(&current).await?;
            if actual != **page {
                let exchange = saved_mode::restoration(**page)?
                    .filter(|change| *change.expected() == actual)
                    .ok_or(RecoveryError::Stale)?;
                if current != original {
                    self.write_direct_vfo(&current, &original).await?;
                }
                self.restore_dv_page(&original, exchange).await?;
                return Ok(RecoveryOutcome::Restored);
            }
            if current != original {
                self.apply_dv_223(&current, &original, actual).await?;
            }
        } else if current != original {
            self.write_direct_vfo(&current, &original).await?;
        }
        Ok(if current == original {
            RecoveryOutcome::Unchanged
        } else {
            RecoveryOutcome::Restored
        })
    }
}
