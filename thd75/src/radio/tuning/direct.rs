//! Selected VFO tuning with the short FQ form and full FO verification.

use super::Radio;
use crate::error::Error;
use crate::protocol::frequency::Interval;
use crate::protocol::{Command, VfoFrequencyChange};
use crate::radio::AZIMUTH_AUTOMATION_FIRMWARE;
use crate::types::{
    Band, BandMode, BeaconMode, CatChannelRecord, ChannelMode, Frequency, OperatingMode,
    SerialInformation, ShiftDirection, StepSize, TncDataBand, TncMode, ToneMode, TuningMode,
    UsbAudioOutput,
};
use kenwood_transport::Transport;

mod journal;
mod saved_mode;

/// Original VFO settings and verified destination of a [`Radio::direct_tune`].
///
/// The receipt binds restoration to the serial number and model code read by
/// `AE`. Dropping it leaves the tuned frequency in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectTuneReceipt {
    original: DirectVfo,
    target: Frequency,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectVfo {
    identity: SerialInformation,
    band: Band,
    data_band: TncDataBand,
    display: BandMode,
    other_mode: TuningMode,
    channel: CatChannelRecord,
}

impl DirectTuneReceipt {
    /// The band whose VFO was checked and tuned.
    #[must_use]
    pub const fn band(&self) -> Band {
        self.original.band
    }

    /// The complete `FO` record before the frequency change.
    #[must_use]
    pub const fn original(&self) -> &CatChannelRecord {
        &self.original.channel
    }

    /// Frequency confirmed by both `FQ` and `FO` after tuning.
    #[must_use]
    pub const fn target(&self) -> Frequency {
        self.target
    }

    fn tuned(&self) -> DirectVfo {
        let mut expected = self.original.clone();
        expected.channel.receive_frequency = self.target;
        expected
    }
}

/// A direct tune or its restoration failed a precondition, exchange or readback.
///
/// Top-level [`Self::UnsupportedTarget`] and [`Self::StaleReceipt`] precede
/// any setting change. [`Self::ModeMemoryRecovery`] wraps failures after
/// dispatching a saved-mode selection, including a subsequent state mismatch.
#[derive(Debug, thiserror::Error)]
pub enum DirectTuneError {
    /// The target falls outside the active tuning interval or step grid.
    #[error("keep both frequencies on the selected VFO step grid within one supported interval")]
    UnsupportedTarget,
    /// The transport identifies neither interface or reports conflicting interfaces.
    #[error("direct tuning requires an identified USB serial or Bluetooth connection")]
    UnsupportedTransport,
    /// The live firmware or model code lies outside the tested configuration.
    #[error("direct tuning requires a K01 radio running 1.03.AZM")]
    UnsupportedRadio,
    /// The requested operation needs USB programming access to the mode table.
    #[error("use a USB serial connection for Band B DV tuning at 223 MHz")]
    ProgrammingConnectionRequired,
    /// The battery did not report two thirds, full or charging.
    #[error("charge the radio before the Band B mode check")]
    InsufficientPower,
    /// Page 7 is outside the tested saved step and mode combinations.
    #[error("check the saved Band B step and mode before tuning at 223 MHz")]
    UnsupportedModeMemory,
    /// A saved-mode change may remain after a failed tune or page restoration.
    #[error(
        "check the VFO and compare page 7 with the original backup before further tuning: {source}"
    )]
    ModeMemoryRecovery {
        /// First failed operation since the mode selection.
        #[source]
        source: Box<Self>,
    },
    /// The TNC, beacon mode, auto information or USB output is incompatible.
    #[error("direct tuning requires TNC off, manual beaconing, AI off and USB audio")]
    IncompatibleSettings,
    /// The other band is selected.
    #[error("select the requested band before direct tuning")]
    InactiveBand,
    /// Tuning mode, operating mode, tuning step or VFO settings differ.
    #[error("check the selected VFO mode, shift, reverse and step settings")]
    IncompatibleVfo,
    /// The frequency read by `FQ` differs from the receive frequency read by `FO`.
    #[error("FQ reported {short} and FO reported {full}")]
    InconsistentFrequency {
        /// Frequency reported by `FQ`.
        short: Frequency,
        /// Frequency reported by `FO`.
        full: Frequency,
    },
    /// The radio identity, band settings or tuned record differs from the receipt.
    #[error("radio identity or band settings changed since direct tuning, restore skipped")]
    StaleReceipt,
    /// The post-write VFO record or band settings differ from the expected state.
    #[error(
        "verification failed for {requested}, read back {actual}. Check FO and both tuning modes"
    )]
    VerificationFailed {
        /// Intended receive frequency.
        requested: Frequency,
        /// Observed receive frequency. It may match even if other fields changed.
        actual: Frequency,
    },
    /// An identity, state, frequency or readback exchange failed.
    #[error(transparent)]
    Cat {
        /// Underlying radio error, including transport, rejection and protocol errors.
        #[from]
        source: Error,
    },
}

impl Interval {
    fn accepts(self, channel: &CatChannelRecord) -> bool {
        let transmit = match self {
            Self::VhfA | Self::VhfB | Self::UhfB => StepSize::Hz5000,
            Self::HighVhf => StepSize::Hz50000,
            Self::Vhf220 | Self::Dv223 => StepSize::Hz20000,
            Self::UhfA => StepSize::Hz25000,
        };
        if channel.transmit_step != transmit {
            return false;
        }
        let profile = (channel.mode, channel.shift, channel.reverse);
        match self {
            Self::VhfA => profile == (ChannelMode::Dv, ShiftDirection::Simplex, true),
            Self::HighVhf => profile == (ChannelMode::Fm, ShiftDirection::Simplex, false),
            Self::Dv223 => profile == (ChannelMode::Dv, ShiftDirection::Simplex, false),
            Self::VhfB => {
                (channel.receive_step != StepSize::Hz20000 || channel.mode == ChannelMode::Fm)
                    && matches!(
                        profile,
                        (
                            ChannelMode::Fm | ChannelMode::Dv,
                            ShiftDirection::Minus,
                            false
                        )
                    )
            }
            Self::Vhf220 | Self::UhfA | Self::UhfB => matches!(
                profile,
                (
                    ChannelMode::Fm | ChannelMode::Dv,
                    ShiftDirection::Simplex,
                    false
                )
            ),
        }
    }
}

impl<T: Transport> Radio<T> {
    /// Tune the selected VFO and check the complete channel record.
    ///
    /// Requires a K01 radio running `1.03.AZM` over USB serial or Bluetooth.
    /// Select the band first in single or dual mode. Both frequencies must
    /// be on the active receive step grid and in the same interval below.
    /// The lower bound is inclusive and the upper bound exclusive.
    ///
    /// | Band | Interval (MHz) | Mode | Shift | Reverse | RX step (kHz) | TX step (kHz) |
    /// |------|----------------|------|-------|---------|---------------|---------------|
    /// | A | 146.600..147 | DV | simplex | on | 5 | 5 |
    /// | A | 222..223.920 | FM or DV | simplex | off | 20 | 20 |
    /// | A | 445..447 | FM or DV | simplex | off | 12.5 or 25 | 25 |
    /// | B | 145.100..145.500 | FM or DV | minus | off | 5 or 10 | 5 |
    /// | B | 145.100..145.500 | FM | minus | off | 20 | 5 |
    /// | B | 174..216 | FM | simplex | off | 25 or 50 | 50 |
    /// | B | 445..447 | FM or DV | simplex | off | 5 | 5 |
    ///
    /// Use VFO mode, manual beaconing and USB audio. Tone, fine tuning, TNC
    /// and auto information must be off. For Band B DV at 223 MHz use
    /// [`Self::direct_tune_223`], which also checks the saved mode.
    ///
    /// Reads the radio identity and settings, then checks that `FQ` and
    /// `FO` agree. A matching target needs no write. Otherwise sends one
    /// `FQ` write, requires the exact band and frequency reply and repeats
    /// the checks. Every decoded `FO` field except receive frequency must
    /// match. The band display, TNC data band and the other band's tuning
    /// mode must also match. Keep other controls idle throughout these exchanges.
    ///
    /// [`Self::step_tune`] checks frequency progress only.
    ///
    /// # Errors
    ///
    /// Returns [`DirectTuneError`] if a check or CAT exchange fails.
    /// Errors and cancellation can leave a frequency change in effect.
    /// Check [`Self::cat_recovery_required`] and read the VFO before
    /// further tuning. There is no automatic retry or rollback.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::{Radio, transport::SerialTransport, types::{Band, Frequency}};
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = Radio::new(SerialTransport::open("/dev/ttyACM0")?);
    /// // Start in single-band mode on Band B, in FM VFO at 145.240 MHz.
    /// let target = Frequency::from_mhz_str("145.245")?;
    /// let receipt = radio.direct_tune(Band::B, target).await?;
    /// assert_eq!(receipt.target(), target);
    /// let restored = radio.restore_direct_tune(&receipt).await?;
    /// assert_eq!(restored, receipt.original().receive_frequency);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn direct_tune(
        &mut self,
        band: Band,
        target: Frequency,
    ) -> Result<DirectTuneReceipt, DirectTuneError> {
        let receipt = self.plan_direct_tune(band, target).await?;
        if receipt.original().receive_frequency != target {
            self.write_direct_vfo(&receipt.original, &receipt.tuned())
                .await?;
        }
        Ok(receipt)
    }

    async fn plan_direct_tune(
        &mut self,
        band: Band,
        target: Frequency,
    ) -> Result<DirectTuneReceipt, DirectTuneError> {
        let interval = Interval::at(band, target).ok_or(DirectTuneError::UnsupportedTarget)?;
        if interval == Interval::Dv223
            || !StepSize::ALL
                .into_iter()
                .any(|step| interval.supports(step) && target.is_aligned_to(step))
        {
            return Err(DirectTuneError::UnsupportedTarget);
        }
        let original = self.read_direct_vfo(band).await?;
        if VfoFrequencyChange::new(band, &original.channel, target).is_none() {
            return Err(DirectTuneError::UnsupportedTarget);
        }
        Ok(DirectTuneReceipt { original, target })
    }

    /// Restore the original VFO frequency from [`Self::direct_tune`] or
    /// [`Self::direct_tune_223`]. A receipt from the latter repeats the
    /// same USB page checks and conditional mode restoration.
    ///
    /// Checks the same settings as tuning, then requires the serial number,
    /// model code, selected band, band display, TNC data band, other band's
    /// tuning mode and complete tuned `FO` record in the receipt. Verifies
    /// the restored record against the original and returns its frequency.
    ///
    /// # Errors
    ///
    /// Returns [`DirectTuneError::StaleReceipt`] before writing if the
    /// checked radio or record differs. Other checks, errors and cancellation
    /// have the same contract as [`Self::direct_tune`].
    pub async fn restore_direct_tune(
        &mut self,
        receipt: &DirectTuneReceipt,
    ) -> Result<Frequency, DirectTuneError> {
        let current = self.read_direct_vfo(receipt.band()).await?;
        if current != receipt.tuned() {
            return Err(DirectTuneError::StaleReceipt);
        }
        if current != receipt.original {
            if Interval::at(receipt.band(), receipt.target) == Some(Interval::Dv223) {
                self.write_dv_223(&current, &receipt.original).await?;
            } else {
                self.write_direct_vfo(&current, &receipt.original).await?;
            }
        }
        Ok(receipt.original().receive_frequency)
    }

    async fn read_direct_vfo(&mut self, band: Band) -> Result<DirectVfo, DirectTuneError> {
        if self.transport.uses_usb_serial() == self.transport.uses_bluetooth() {
            return Err(DirectTuneError::UnsupportedTransport);
        }
        let _model = self.identify().await?;
        if self.get_firmware_version().await?.as_str() != AZIMUTH_AUTOMATION_FIRMWARE {
            return Err(DirectTuneError::UnsupportedRadio);
        }
        let identity = self.get_serial_information().await?;
        if identity.model_code().as_str() != "K01" {
            return Err(DirectTuneError::UnsupportedRadio);
        }
        let tnc = self.get_tnc_mode().await?;
        if tnc.mode != TncMode::Off
            || self.get_beacon_mode().await? != BeaconMode::Manual
            || self.get_auto_info().await?
            || self.get_usb_audio_output().await? != UsbAudioOutput::Audio
        {
            return Err(DirectTuneError::IncompatibleSettings);
        }
        let display = self.get_band_mode().await?;
        if self.get_band().await? != band {
            return Err(DirectTuneError::InactiveBand);
        }
        let other = match band {
            Band::A => Band::B,
            Band::B => Band::A,
        };
        let other_mode = self.get_tuning_mode(other).await?;
        if self.get_tuning_mode(band).await? != TuningMode::Vfo {
            return Err(DirectTuneError::IncompatibleVfo);
        }
        let mode = self.get_operating_mode(band).await?;
        let step = self.get_step_size(band).await?;
        if !matches!(
            step,
            StepSize::Hz5000
                | StepSize::Hz10000
                | StepSize::Hz12500
                | StepSize::Hz20000
                | StepSize::Hz25000
                | StepSize::Hz50000
        ) || self.get_fine_tune().await?
        {
            return Err(DirectTuneError::IncompatibleVfo);
        }
        let short = self.get_frequency(band).await?;
        let full = self.get_frequency_full(band).await?;
        if full.receive_frequency != short {
            return Err(DirectTuneError::InconsistentFrequency {
                short,
                full: full.receive_frequency,
            });
        }
        let interval = Interval::at(band, short).ok_or(DirectTuneError::IncompatibleVfo)?;
        if !interval.supports(step)
            || (interval == Interval::Dv223 && display != BandMode::Single)
            || !short.is_aligned_to(step)
            || full.receive_step != step
            || OperatingMode::from(full.mode) != mode
            || full.fine_tuning
            || full.tone_mode != ToneMode::Off
            || !interval.accepts(&full)
        {
            return Err(DirectTuneError::IncompatibleVfo);
        }
        Ok(DirectVfo {
            identity,
            band,
            data_band: tnc.data_band,
            display,
            other_mode,
            channel: full,
        })
    }

    async fn write_direct_vfo(
        &mut self,
        current: &DirectVfo,
        expected: &DirectVfo,
    ) -> Result<(), DirectTuneError> {
        let requested = expected.channel.receive_frequency;
        if current.band != expected.band {
            return Err(DirectTuneError::IncompatibleVfo);
        }
        let change = VfoFrequencyChange::new(current.band, &current.channel, requested)
            .ok_or(DirectTuneError::UnsupportedTarget)?;
        // Response correlation already requires the exact band and frequency.
        let _echo = self.execute(Command::SetFrequency { change }).await?;
        let actual = self.read_direct_vfo(expected.band).await?;
        if actual != *expected {
            return Err(DirectTuneError::VerificationFailed {
                requested,
                actual: actual.channel.receive_frequency,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
