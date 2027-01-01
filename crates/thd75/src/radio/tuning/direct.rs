//! Tunes the active band in one jump.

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

/// What [`Radio::direct_tune`] has changed.
///
/// [`Radio::restore_direct_tune`] goes back with it, on the same radio only.
/// Dropping it changes nothing.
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
    /// Returns the band.
    #[must_use]
    pub const fn band(&self) -> Band {
        self.original.band
    }

    /// Returns the settings of the band before the change (`FO`).
    #[must_use]
    pub const fn original(&self) -> &CatChannelRecord {
        &self.original.channel
    }

    /// Returns the new frequency.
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

/// Why a direct tune, or the way back, failed.
///
/// [`UnsupportedTarget`](Self::UnsupportedTarget),
/// [`DvRefused`](Self::DvRefused) and [`StaleReceipt`](Self::StaleReceipt) mean
/// that nothing was changed. After any other error the frequency can be a new
/// one.
#[derive(Debug, thiserror::Error)]
pub enum DirectTuneError {
    /// The new frequency is not in the range of the present one, or not on its step
    /// grid.
    #[error(
        "one jump works only inside a known range of the band, and from step to step of its \
         receive step"
    )]
    UnsupportedTarget,
    /// The transport does not tell whether it uses USB or Bluetooth.
    #[error("a jump needs a connection over USB or Bluetooth")]
    UnsupportedTransport,
    /// The radio has another firmware or model code.
    #[error("a jump needs a radio with the model code K01 and the firmware 1.03.AZM")]
    UnsupportedRadio,
    /// The saved mode can be checked only over USB.
    #[error("a jump of Band B in DV at 223 MHz needs a connection over USB")]
    ProgrammingConnectionRequired,
    /// The battery is below two thirds, and the radio does not charge over USB.
    #[error("the battery is too low to check the saved mode of Band B; charge the radio first")]
    InsufficientPower,
    /// The saved step of Band B at 223 MHz is not 20 kHz, or its saved mode is
    /// neither FM nor DV.
    #[error("at 223 MHz the saved step of Band B must be 20 kHz, and its saved mode FM or DV")]
    UnsupportedModeMemory,
    /// The radio refused the command that selects DV, so its saved mode is still
    /// FM. The frequency was not changed.
    #[error("the radio did not select DV for Band B, so nothing was changed: {source}")]
    DvRefused {
        /// How it refused the command.
        #[source]
        source: Error,
    },
    /// An operation failed after the saved mode was changed.
    #[error(
        "{source}; the saved mode of Band B had been changed, so check the band and compare \
         memory page 0x0007 with a backup"
    )]
    ModeMemoryRecovery {
        /// The first operation that failed.
        #[source]
        source: Box<Self>,
    },
    /// The TNC, the beacon mode, the reports or the USB audio output have other
    /// settings than [`Radio::direct_tune`] needs.
    #[error(
        "a jump needs the TNC off, beacons sent by hand, no automatic reports and received sound \
         on the USB audio output"
    )]
    IncompatibleSettings,
    /// The other band is the active one.
    #[error("the other band is the active one")]
    InactiveBand,
    /// The band is not in VFO mode, or its mode, steps, shift, tone or fine tuning
    /// do not fit.
    #[error(
        "the band is not in VFO mode, or its mode, steps, shift, tone or fine tuning do not fit \
         this range"
    )]
    IncompatibleVfo,
    /// The two commands returned different frequencies.
    #[error("the radio reported two frequencies for the band: {short} (FQ) and {full} (FO)")]
    InconsistentFrequency {
        /// What `FQ` returned.
        short: Frequency,
        /// What `FO` returned.
        full: Frequency,
    },
    /// This is another radio, or its settings have changed since the direct tune.
    #[error("this is another radio, or it was changed after the jump; nothing was set back")]
    StaleReceipt,
    /// After the change, the settings of the band are not as expected.
    #[error(
        "after the jump to {requested} the radio is at {actual}, or has another setting that is \
         not as before; check the band"
    )]
    VerificationFailed {
        /// The frequency that was requested.
        requested: Frequency,
        /// The frequency that was read. It can be right while another setting is not.
        actual: Frequency,
    },
    /// A command failed.
    #[error(transparent)]
    Cat {
        /// Its error.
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
    /// Changes the frequency of the active band in one jump.
    ///
    /// This works only on a TH-D75A with the model code `K01` and the firmware
    /// `1.03.AZM`. The present and the new frequency must be in the same range of
    /// this table and on the grid of the receive step:
    ///
    /// | Band | Range (MHz) | Mode | Shift | Reverse | Receive step (kHz) | Transmit step (kHz) |
    /// | --- | --- | --- | --- | --- | --- | --- |
    /// | A | 146.600 to 147 | DV | simplex | on | 5 | 5 |
    /// | A | 222 to 223.920 | FM or DV | simplex | off | 20 | 20 |
    /// | A | 445 to 447 | FM or DV | simplex | off | 12.5 or 25 | 25 |
    /// | B | 145.100 to 145.500 | FM or DV | minus | off | 5 or 10 | 5 |
    /// | B | 145.100 to 145.500 | FM | minus | off | 20 | 5 |
    /// | B | 174 to 216 | FM | simplex | off | 25 or 50 | 50 |
    /// | B | 445 to 447 | FM or DV | simplex | off | 5 | 5 |
    ///
    /// The upper end does not belong to a range. For Band B in DV at 223 MHz use
    /// [`direct_tune_223`](Self::direct_tune_223).
    ///
    /// The radio must have these settings:
    ///
    /// - the band is the active one and in VFO mode;
    /// - tone and fine tuning are off;
    /// - the TNC is off, and the beacon mode is `Manual`;
    /// - the radio does not report changes (`AI`), and its USB audio output is
    ///   `AF`.
    ///
    /// This checks the radio and all these settings, sends one `FQ` command, and
    /// checks again that nothing but the frequency has changed. Do not use the
    /// radio meanwhile. If the band has the new frequency already, nothing is sent.
    ///
    /// # Errors
    ///
    /// Returns a [`DirectTuneError`]. The frequency can have changed nevertheless,
    /// also if the future is dropped. Nothing is repeated or set back, so read the
    /// frequency before you go on.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::{Radio, transport::SerialTransport, types::{Band, Frequency}};
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = Radio::new(SerialTransport::open("/dev/ttyACM0")?);
    /// // Band B is active and at 145.240 MHz in FM.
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

    /// Goes back to the frequency before [`direct_tune`](Self::direct_tune) or
    /// [`direct_tune_223`](Self::direct_tune_223), and returns it.
    ///
    /// The radio, its bands and the settings must still be as the receipt says.
    /// After `direct_tune_223` this checks the saved mode in the same way.
    ///
    /// # Errors
    ///
    /// Returns [`DirectTuneError::StaleReceipt`], without a change, if something
    /// differs, and otherwise the errors of the method that made the receipt.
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
        // `execute` accepts only a reply with this band and this frequency.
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
