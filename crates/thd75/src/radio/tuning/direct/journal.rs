//! Direct tuning with a journal.

use super::{
    Band, DirectTuneError, DirectTuneReceipt, DirectVfo, Frequency, Interval, Radio,
    SerialInformation, StepSize, Transport, saved_mode,
};
use crate::protocol::programming::PAGE_SIZE;
use crate::recovery::{
    Action, Record, RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, Tune,
};

impl DirectVfo {
    // The settings that must be the same before the way back: all but the band, the
    // radio and the receive frequency. The bytes are no CAT text.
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
    /// Does the same as [`direct_tune`](Self::direct_tune), and saves the old
    /// settings in a [journal](crate::recovery) before it changes the frequency.
    ///
    /// The file stays after the change; see [`RecoveryJournal`]. If the band has
    /// the new frequency already, no file is made.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Pending`], before anything is sent, if the file
    /// exists, and other errors of the file before the frequency is changed. An
    /// error of [`direct_tune`](Self::direct_tune) comes as
    /// [`RecoveryError::DirectTune`]. If the frequency can have changed, also
    /// because the future was dropped, the file is there for
    /// [`RecoveryJournal::recover`].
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

    /// Does the same as [`direct_tune_223`](Self::direct_tune_223), and saves the
    /// old settings and the memory page with the saved mode in a
    /// [journal](crate::recovery) before it changes them.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`direct_tune_journaled`](Self::direct_tune_journaled). An error of
    /// [`direct_tune_223`](Self::direct_tune_223) comes as
    /// [`RecoveryError::DirectTune`]. After [`DirectTuneError::DvRefused`] the file
    /// is removed again.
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
            match self
                .apply_dv_223(&receipt.original, &receipt.tuned(), page)
                .await
            {
                Err(refused @ DirectTuneError::DvRefused { .. }) => {
                    return Err(journal.remove_after(refused.into()));
                }
                result => result?,
            }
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
