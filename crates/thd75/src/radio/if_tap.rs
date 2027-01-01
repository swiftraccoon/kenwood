//! Sends the intermediate frequency (IF) or the detector signal of Band B to
//! the computer, and sets the radio back afterwards.
//!
//! | Step | Method |
//! | --- | --- |
//! | Switch to the signal | [`Radio::enter_if_tap`] |
//! | Tune Band B meanwhile | [`IfTapSession::step_to_frequency`] |
//! | Set the radio back | [`IfTapSession::exit`] |
//!
//! The computer sees the USB audio output of the radio (Menu 102) as an audio
//! input "ADC stream IN", mono, 48 kHz. The IF is centered on 12 kHz and
//! reaches from about 3 to 19.5 kHz. It comes only from the VHF and UHF
//! receiver, not from the one for MW and SW. An open squelch gives noise even
//! without a signal.
//!
//! Meanwhile the speaker plays the same signal, and Band A is hidden and
//! silent. The radio refuses `FO` and `BC` while the IF is on.

use std::sync::Arc;

use crate::error::{Error, ProtocolError, ValidationError};
use crate::types::{
    Band, BandMode, Frequency, OperatingMode, SquelchLevel, StepSize, TuningMode, UsbAudioOutput,
};
use kenwood_transport::Transport;

use super::Radio;

pub use super::tuning::{MAX_RETUNE_STALLS, MAX_RETUNE_STEPS};

use super::tuning::preflight_walk;

/// What [`Radio::enter_if_tap`] sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IfTapConfig {
    operating_mode: OperatingMode,
    squelch: SquelchLevel,
    step: Option<StepSize>,
    output: UsbAudioOutput,
}

impl IfTapConfig {
    /// Selects the IF, this mode, and an open squelch. The tuning step stays.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::IfTapDigitalMode`] for DV and DR.
    pub const fn new(operating_mode: OperatingMode) -> Result<Self, ValidationError> {
        if matches!(operating_mode, OperatingMode::Dv | OperatingMode::Dr) {
            return Err(ValidationError::IfTapDigitalMode {
                mode: operating_mode,
            });
        }
        Ok(Self {
            operating_mode,
            squelch: SquelchLevel::OPEN,
            step: None,
            output: UsbAudioOutput::IntermediateFrequency,
        })
    }

    /// Also sets the tuning step of Band B.
    #[must_use]
    pub const fn with_step(mut self, step: StepSize) -> Self {
        self.step = Some(step);
        self
    }

    /// Sets this squelch level instead of an open squelch.
    #[must_use]
    pub const fn with_squelch(mut self, squelch: SquelchLevel) -> Self {
        self.squelch = squelch;
        self
    }

    /// Selects the detector signal instead of the IF.
    #[must_use]
    pub const fn with_detect_output(mut self) -> Self {
        self.output = UsbAudioOutput::Detect;
        self
    }

    /// Returns the selected output.
    #[must_use]
    pub const fn output(self) -> UsbAudioOutput {
        self.output
    }
}

/// The settings of the radio before [`Radio::enter_if_tap`].
///
/// They belong to one session of one [`Radio`]. After everything is set back,
/// the radio refuses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfTapSavedState {
    lease: Arc<()>,
    active_band: Band,
    band_mode: BandMode,
    output: UsbAudioOutput,
    squelch: SquelchLevel,
    operating_mode: OperatingMode,
    band_b_frequency: Frequency,
    step: StepSize,
}

impl IfTapSavedState {
    /// Returns the frequency of Band B before the session.
    #[must_use]
    pub const fn band_b_frequency(&self) -> Frequency {
        self.band_b_frequency
    }

    /// Returns how to set an old value at the radio, for a step that
    /// [`Radio::restore_if_tap`] could not do.
    ///
    /// The sentence names the keys or the menu and the value, such as `Select Band
    /// B, press [F], then [MONI], choose 2, and press [ENT].` For several steps
    /// keep the order of [`IfTapRestoreStep`].
    ///
    /// `None` means that this step sets no old value: the check of the settings,
    /// and the received sound if another output was selected before.
    #[must_use]
    pub fn by_hand(&self, step: IfTapRestoreStep) -> Option<String> {
        let sentence = match step {
            IfTapRestoreStep::MatchSnapshot => return None,
            IfTapRestoreStep::ForceAudioOutput if self.output != UsbAudioOutput::Audio => {
                return None;
            }
            IfTapRestoreStep::ForceAudioOutput | IfTapRestoreStep::SavedOutput => {
                let item = match self.output {
                    UsbAudioOutput::Audio => "AF",
                    UsbAudioOutput::IntermediateFrequency => "IF",
                    UsbAudioOutput::Detect => "Detect",
                };
                format!("Set Menu 102 to {item}.")
            }
            IfTapRestoreStep::StepSize => format!(
                "Select Band B, press [VFO], [F], then [PF2], choose {}, and press [A/B].",
                self.step
            ),
            IfTapRestoreStep::Frequency => format!(
                "Select Band B, press [VFO], then [ENT], and enter {}.",
                self.band_b_frequency
            ),
            IfTapRestoreStep::Squelch => format!(
                "Select Band B, press [F], then [MONI], choose {}, and press [ENT].",
                self.squelch.as_raw()
            ),
            // `[MODE]` leads to CW, and Menu 171 chooses the sideband.
            IfTapRestoreStep::OperatingMode if self.operating_mode == OperatingMode::CwReverse => {
                "Select Band B, press [MODE] until the display shows CW, and set Menu 171 to \
                 Reverse."
                    .to_owned()
            }
            IfTapRestoreStep::OperatingMode => format!(
                "Select Band B, and press [MODE] until the display shows {}.",
                self.operating_mode
            ),
            IfTapRestoreStep::BandMode => {
                let shown = match self.band_mode {
                    BandMode::Dual => "both bands are",
                    BandMode::Single => "one band is",
                };
                format!("Press [F], then [A/B], until {shown} shown.")
            }
            IfTapRestoreStep::ActiveBand => {
                format!("Press [A/B] until Band {} is selected.", self.active_band)
            }
        };
        Some(sentence)
    }

    /// The steps that set the radio back to these settings, in their order.
    fn restore_steps(&self) -> Vec<IfTapRestoreStep> {
        let mut steps = vec![
            IfTapRestoreStep::ForceAudioOutput,
            IfTapRestoreStep::StepSize,
            IfTapRestoreStep::Frequency,
            IfTapRestoreStep::Squelch,
            IfTapRestoreStep::OperatingMode,
            IfTapRestoreStep::BandMode,
            IfTapRestoreStep::ActiveBand,
        ];
        if self.output != UsbAudioOutput::Audio {
            steps.push(IfTapRestoreStep::SavedOutput);
        }
        steps
    }
}

/// The steps of [`Radio::restore_if_tap`], in the order in which they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfTapRestoreStep {
    /// Checks that the settings belong to the open session of this radio.
    MatchSnapshot,
    /// Selects the received sound, because the radio refuses some of the next steps
    /// while the IF is on.
    ForceAudioOutput,
    /// Sets the tuning step of Band B, which the way back to the frequency needs.
    StepSize,
    /// Tunes Band B back, step by step.
    Frequency,
    /// Sets the squelch level of Band B.
    Squelch,
    /// Sets the mode of Band B.
    OperatingMode,
    /// Shows one band or both.
    BandMode,
    /// Selects the active band.
    ActiveBand,
    /// Selects the old output, if it was not the received sound.
    SavedOutput,
}

impl std::fmt::Display for IfTapRestoreStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MatchSnapshot => "check of the saved settings",
            Self::ForceAudioOutput => "received sound on the USB audio output",
            Self::StepSize => "step of Band B",
            Self::Frequency => "frequency of Band B",
            Self::Squelch => "squelch level of Band B",
            Self::OperatingMode => "mode of Band B",
            Self::BandMode => "display of one band or both",
            Self::ActiveBand => "active band",
            Self::SavedOutput => "old USB audio output",
        })
    }
}

/// What [`Radio::restore_if_tap`] could not set back.
///
/// After a failed step the next ones still run. They are left out if the
/// connection is lost or CAT commands are blocked.
#[derive(Debug)]
#[must_use = "a restore report may carry failed or skipped steps"]
pub struct IfTapRestoreReport {
    failures: Vec<(IfTapRestoreStep, Error)>,
    not_attempted: Vec<IfTapRestoreStep>,
}

impl IfTapRestoreReport {
    const fn empty() -> Self {
        Self {
            failures: Vec::new(),
            not_attempted: Vec::new(),
        }
    }

    /// The report if `error` stopped everything before the first command.
    pub(super) fn refused(saved: &IfTapSavedState, error: Error) -> Self {
        Self {
            failures: vec![(IfTapRestoreStep::MatchSnapshot, error)],
            not_attempted: saved.restore_steps(),
        }
    }

    /// Returns whether everything is set back.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.failures.is_empty() && self.not_attempted.is_empty()
    }

    /// Returns the steps that failed, with their errors.
    #[must_use]
    pub fn failures(&self) -> &[(IfTapRestoreStep, Error)] {
        &self.failures
    }

    /// Returns the steps that were left out.
    #[must_use]
    pub fn not_attempted(&self) -> &[IfTapRestoreStep] {
        &self.not_attempted
    }
}

/// Why [`Radio::enter_if_tap`] failed, and what is not set back.
#[derive(Debug, thiserror::Error)]
#[error("the IF output could not be selected: {source}")]
pub struct IfTapEnterError {
    /// The first error.
    #[source]
    pub source: Box<Error>,
    /// What happened when the old settings were set back. It is complete if nothing
    /// had been changed.
    pub rollback: IfTapRestoreReport,
    /// The old settings, if `rollback` is not complete. Pass them to
    /// [`Radio::restore_if_tap`].
    ///
    /// If an earlier session was still open, this is `None`, and
    /// [`Radio::pending_if_tap_state`] has its settings.
    pub snapshot: Option<IfTapSavedState>,
}

impl IfTapEnterError {
    /// The error if nothing was changed.
    pub(super) fn refused(source: Error) -> Self {
        Self {
            source: Box::new(source),
            rollback: IfTapRestoreReport::empty(),
            snapshot: None,
        }
    }
}

/// A radio that sends the IF or the detector signal of Band B.
///
/// End it with [`exit`](Self::exit). Dropping it sets nothing back, but
/// [`Radio::pending_if_tap_state`] keeps the old settings. To use the radio for
/// other things meanwhile, call [`into_saved_state`](Self::into_saved_state).
#[derive(Debug)]
pub struct IfTapSession<'radio, T: Transport> {
    radio: &'radio mut Radio<T>,
    saved: IfTapSavedState,
    config: IfTapConfig,
}

impl<T: Transport> IfTapSession<'_, T> {
    /// Returns the old settings.
    #[must_use]
    pub const fn saved_state(&self) -> &IfTapSavedState {
        &self.saved
    }

    /// Returns the radio, for its methods without I/O.
    #[must_use]
    pub const fn radio(&self) -> &Radio<T> {
        self.radio
    }

    /// Selects another output, which [`step_to_frequency`](Self::step_to_frequency)
    /// then also returns to.
    ///
    /// # Errors
    ///
    /// Returns [`Error::IfTapNotEngaged`] if the radio has another output
    /// afterwards, and the [errors of a CAT
    /// command](Radio#errors-of-a-cat-command).
    pub async fn set_output(&mut self, output: UsbAudioOutput) -> Result<UsbAudioOutput, Error> {
        engage_output(self.radio, output).await?;
        self.config.output = output;
        Ok(output)
    }

    /// Sets the tuning step of Band B. [`exit`](Self::exit) sets the old one back.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if the radio has another step afterwards, and
    /// the [errors of a CAT command](Radio#errors-of-a-cat-command).
    pub async fn set_step(&mut self, step: StepSize) -> Result<(), Error> {
        self.radio.write_and_verify_if_tap_step(step).await
    }

    /// Ends the session and returns the old settings. The radio stays as it is.
    ///
    /// Later tune with [`Radio::retune_if_tap`], and set the radio back with
    /// [`Radio::restore_if_tap`].
    #[must_use]
    pub fn into_saved_state(self) -> IfTapSavedState {
        self.saved
    }

    /// Tunes Band B, and returns the frequency that it reached.
    ///
    /// The output is the received sound meanwhile, because the radio does not tune
    /// while the IF is on. `target` must be a whole number of tuning steps away,
    /// and at most [`MAX_RETUNE_STEPS`]. This is checked twice: from the present
    /// frequency, and with the old tuning step from the frequency before the
    /// session, so that [`exit`](Self::exit) can go back.
    ///
    /// # Errors
    ///
    /// - [`Error::RetuneOffStep`] or [`Error::RetuneSpanTooLarge`]: `target` cannot
    ///   be reached. Nothing was changed.
    /// - [`Error::VfoTuningRequired`]: Band B is no longer in VFO mode. Nothing was
    ///   changed.
    /// - [`Error::RetuneNotVerified`]: [`MAX_RETUNE_STALLS`] steps in a row changed
    ///   nothing, or a step did not lead closer.
    /// - [`Error::IfTapNotEngaged`]: the radio did not return to the output.
    /// - The [errors of a CAT command](Radio#errors-of-a-cat-command).
    ///
    /// After the last three the output can still be the received sound. The session
    /// goes on.
    pub async fn step_to_frequency(&mut self, target: Frequency) -> Result<Frequency, Error> {
        self.radio
            .retune_if_tap(&self.saved, target, self.config.output())
            .await
    }

    /// Sets the radio back, see [`Radio::restore_if_tap`].
    pub async fn exit(self) -> IfTapRestoreReport {
        self.radio.restore_if_tap(self.saved).await
    }
}

/// Selects an output and reads it back.
async fn engage_output<T: Transport>(
    radio: &mut Radio<T>,
    output: UsbAudioOutput,
) -> Result<(), Error> {
    let semantic_rejection = match radio.set_usb_audio_output(output).await {
        Ok(()) => None,
        Err(error @ (Error::CommandRejected { .. } | Error::NotAvailableInCurrentMode { .. })) => {
            Some(error)
        }
        Err(error) => return Err(error),
    };
    let actual = radio.get_usb_audio_output().await?;
    if actual == output {
        Ok(())
    } else if let Some(error) = semantic_rejection {
        Err(error)
    } else {
        Err(Error::IfTapNotEngaged {
            requested: output,
            actual,
        })
    }
}

impl<T: Transport> Radio<T> {
    /// Returns the settings from before [`enter_if_tap`](Self::enter_if_tap), as
    /// long as they are not all set back.
    ///
    /// They are there from the first change, also if the future or the session is
    /// dropped. Pass a clone to [`restore_if_tap`](Self::restore_if_tap).
    #[must_use]
    pub const fn pending_if_tap_state(&self) -> Option<&IfTapSavedState> {
        self.if_tap_saved.as_ref()
    }

    fn matches_if_tap_state(&self, saved: &IfTapSavedState) -> bool {
        self.if_tap_saved
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.lease, &saved.lease))
    }

    /// Sends the IF or the detector signal of Band B to the USB audio output.
    ///
    /// Band B must be in VFO mode. This saves the settings that it is about to
    /// change, and then sets one after the other, and reads each back:
    ///
    /// 1. Band B as the active band;
    /// 2. the display of a single band;
    /// 3. the tuning step, if the configuration has one;
    /// 4. the mode;
    /// 5. the squelch level;
    /// 6. the output.
    ///
    /// After an error it sets the old settings back.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::Radio;
    /// # use kenwood_thd75::transport::SerialTransport;
    /// # use kenwood_thd75::types::{Frequency, OperatingMode};
    /// # use kenwood_thd75::IfTapConfig;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let transport = SerialTransport::open("/dev/cu.usbmodem101")?;
    /// let mut radio = Radio::new(transport);
    ///
    /// let mut session = radio
    ///     .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
    ///     .await?;
    /// session
    ///     .step_to_frequency(Frequency::from_mhz_str("145.240")?)
    ///     .await?;
    /// // Record the audio input "ADC stream IN" here.
    /// let report = session.exit().await;
    /// assert!(report.is_complete());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an [`IfTapEnterError`]. Its source is
    ///
    /// - [`Error::IfTapRestorePending`] if an earlier session was not set back;
    /// - [`Error::VfoTuningRequired`] if Band B is not in VFO mode;
    /// - [`Error::IfTapNotEngaged`] if the radio has another output afterwards;
    /// - one of the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn enter_if_tap(
        &mut self,
        config: IfTapConfig,
    ) -> Result<IfTapSession<'_, T>, IfTapEnterError> {
        let saved = self
            .read_if_tap_state()
            .await
            .map_err(IfTapEnterError::refused)?;
        self.if_tap_saved = Some(saved.clone());

        if let Err(source) = self.configure_if_tap(config).await {
            let rollback = self.restore_if_tap(saved.clone()).await;
            let snapshot = if rollback.is_complete() {
                None
            } else {
                Some(saved)
            };
            return Err(IfTapEnterError {
                source: Box::new(source),
                rollback,
                snapshot,
            });
        }

        Ok(IfTapSession {
            radio: self,
            saved,
            config,
        })
    }

    /// Reads the settings that [`enter_if_tap`](Self::enter_if_tap) will change.
    async fn read_if_tap_state(&mut self) -> Result<IfTapSavedState, Error> {
        if self.if_tap_saved.is_some() {
            return Err(Error::IfTapRestorePending);
        }
        let tuning_mode = self.get_tuning_mode(Band::B).await?;
        if tuning_mode != TuningMode::Vfo {
            return Err(Error::VfoTuningRequired {
                band: Band::B,
                current: tuning_mode,
            });
        }
        Ok(IfTapSavedState {
            lease: Arc::new(()),
            active_band: self.get_band().await?,
            band_mode: self.get_band_mode().await?,
            output: self.get_usb_audio_output().await?,
            squelch: self.get_squelch(Band::B).await?,
            operating_mode: self.get_operating_mode(Band::B).await?,
            band_b_frequency: self.get_frequency(Band::B).await?,
            step: self.get_step_size(Band::B).await?,
        })
    }

    /// Sets the configuration. After an error the caller sets the radio back.
    async fn configure_if_tap(&mut self, config: IfTapConfig) -> Result<(), Error> {
        self.write_and_verify_if_tap_band(Band::B).await?;
        self.write_and_verify_if_tap_band_mode(BandMode::Single)
            .await?;
        if let Some(step) = config.step {
            self.write_and_verify_if_tap_step(step).await?;
        }
        self.write_and_verify_if_tap_operating_mode(config.operating_mode)
            .await?;
        self.write_and_verify_if_tap_squelch(config.squelch).await?;
        engage_output(self, config.output()).await
    }

    /// Tunes Band B while the IF or the detector signal is on.
    ///
    /// This does the same as [`IfTapSession::step_to_frequency`], for a session
    /// that ended with [`IfTapSession::into_saved_state`]. The output is
    /// `engaged_output` afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`Error::IfTapSnapshotMismatch`] if `saved` does not belong to the
    /// open session of this radio, and otherwise the errors of `step_to_frequency`.
    pub async fn retune_if_tap(
        &mut self,
        saved: &IfTapSavedState,
        target: Frequency,
        engaged_output: UsbAudioOutput,
    ) -> Result<Frequency, Error> {
        if !self.matches_if_tap_state(saved) {
            return Err(Error::IfTapSnapshotMismatch);
        }
        let current = self.get_frequency(Band::B).await?;
        let step = self.get_step_size(Band::B).await?;
        preflight_walk(current, target, step)?;
        preflight_walk(saved.band_b_frequency, target, saved.step)?;
        let tuning_mode = self.get_tuning_mode(Band::B).await?;
        if tuning_mode != TuningMode::Vfo {
            return Err(Error::VfoTuningRequired {
                band: Band::B,
                current: tuning_mode,
            });
        }
        if self.get_band().await? != Band::B {
            self.write_and_verify_if_tap_band(Band::B).await?;
        }
        if current == target {
            engage_output(self, engaged_output).await?;
            return Ok(current);
        }

        // The radio does not tune while the IF is on.
        engage_output(self, UsbAudioOutput::Audio).await?;
        let landed = self
            .verified_step_walk(Band::B, current, target, step)
            .await?;
        engage_output(self, engaged_output).await?;
        Ok(landed)
    }

    /// Sets everything back that [`enter_if_tap`](Self::enter_if_tap) has changed.
    ///
    /// [`IfTapRestoreStep`] lists the steps in their order. Each value is read
    /// back. The report tells which steps failed or were left out; in that case
    /// [`pending_if_tap_state`](Self::pending_if_tap_state) keeps the settings for
    /// another try.
    ///
    /// If `saved` does not belong to the open session of this radio, nothing is
    /// sent, and the report has the step [`IfTapRestoreStep::MatchSnapshot`] with
    /// [`Error::IfTapSnapshotMismatch`].
    pub async fn restore_if_tap(&mut self, saved: IfTapSavedState) -> IfTapRestoreReport {
        if !self.matches_if_tap_state(&saved) {
            return IfTapRestoreReport::refused(&saved, Error::IfTapSnapshotMismatch);
        }

        let mut report = IfTapRestoreReport::empty();
        let mut remaining = saved.restore_steps().into_iter();
        for step in remaining.by_ref() {
            let outcome = match step {
                IfTapRestoreStep::MatchSnapshot => {
                    unreachable!("snapshot validation precedes restoration")
                }
                IfTapRestoreStep::ForceAudioOutput => {
                    engage_output(self, UsbAudioOutput::Audio).await
                }
                IfTapRestoreStep::StepSize => self.write_and_verify_if_tap_step(saved.step).await,
                IfTapRestoreStep::Frequency => {
                    self.restore_if_tap_frequency(saved.band_b_frequency).await
                }
                IfTapRestoreStep::Squelch => {
                    self.write_and_verify_if_tap_squelch(saved.squelch).await
                }
                IfTapRestoreStep::OperatingMode => {
                    self.write_and_verify_if_tap_operating_mode(saved.operating_mode)
                        .await
                }
                IfTapRestoreStep::BandMode => {
                    self.write_and_verify_if_tap_band_mode(saved.band_mode)
                        .await
                }
                IfTapRestoreStep::ActiveBand => {
                    self.write_and_verify_if_tap_band(saved.active_band).await
                }
                IfTapRestoreStep::SavedOutput => engage_output(self, saved.output).await,
            };
            if let Err(error) = outcome {
                let recovery_required = error.requires_recovery() || self.cat_recovery_required();
                report.failures.push((step, error));
                if recovery_required {
                    report.not_attempted.extend(remaining);
                    break;
                }
            }
        }
        if report.is_complete() {
            self.if_tap_saved = None;
        }
        report
    }

    /// Tunes Band B back. The output must be the received sound.
    async fn restore_if_tap_frequency(&mut self, target: Frequency) -> Result<(), Error> {
        let current = self.get_frequency(Band::B).await?;
        if current == target {
            return Ok(());
        }
        // `UP` and `DW` act on the active band, which may have changed meanwhile. The
        // step `ActiveBand` selects the old one later.
        if self.get_band().await? != Band::B {
            self.write_and_verify_if_tap_band(Band::B).await?;
        }
        let step = self.get_step_size(Band::B).await?;
        preflight_walk(current, target, step)?;
        let _landed = self
            .verified_step_walk(Band::B, current, target, step)
            .await?;
        Ok(())
    }

    async fn write_and_verify_if_tap_band(&mut self, requested: Band) -> Result<(), Error> {
        let semantic_rejection = semantic_set_rejection(self.set_band(requested).await)?;
        let actual = self.get_band().await?;
        verify_if_tap_write(
            IfTapRestoreStep::ActiveBand,
            &requested,
            &actual,
            semantic_rejection,
        )
    }

    async fn write_and_verify_if_tap_band_mode(
        &mut self,
        requested: BandMode,
    ) -> Result<(), Error> {
        let semantic_rejection = semantic_set_rejection(self.set_band_mode(requested).await)?;
        let actual = self.get_band_mode().await?;
        verify_if_tap_write(
            IfTapRestoreStep::BandMode,
            &requested,
            &actual,
            semantic_rejection,
        )
    }

    async fn write_and_verify_if_tap_step(&mut self, requested: StepSize) -> Result<(), Error> {
        let semantic_rejection =
            semantic_set_rejection(self.set_step_size(Band::B, requested).await)?;
        let actual = self.get_step_size(Band::B).await?;
        verify_if_tap_write(
            IfTapRestoreStep::StepSize,
            &requested,
            &actual,
            semantic_rejection,
        )
    }

    async fn write_and_verify_if_tap_operating_mode(
        &mut self,
        requested: OperatingMode,
    ) -> Result<(), Error> {
        let semantic_rejection =
            semantic_set_rejection(self.set_operating_mode(Band::B, requested).await)?;
        let actual = self.get_operating_mode(Band::B).await?;
        verify_if_tap_write(
            IfTapRestoreStep::OperatingMode,
            &requested,
            &actual,
            semantic_rejection,
        )
    }

    async fn write_and_verify_if_tap_squelch(
        &mut self,
        requested: SquelchLevel,
    ) -> Result<(), Error> {
        let semantic_rejection =
            semantic_set_rejection(self.set_squelch(Band::B, requested).await)?;
        let actual = self.get_squelch(Band::B).await?;
        verify_if_tap_write(
            IfTapRestoreStep::Squelch,
            &requested,
            &actual,
            semantic_rejection,
        )
    }
}

fn semantic_set_rejection(result: Result<(), Error>) -> Result<Option<Error>, Error> {
    match result {
        Ok(()) => Ok(None),
        Err(error @ (Error::CommandRejected { .. } | Error::NotAvailableInCurrentMode { .. })) => {
            Ok(Some(error))
        }
        Err(error) => Err(error),
    }
}

/// Compares a setting with the value that was sent. If they differ, the refusal
/// of the radio is the error, or else the value that it has.
fn verify_if_tap_write<Value: std::fmt::Display + PartialEq>(
    setting: IfTapRestoreStep,
    requested: &Value,
    actual: &Value,
    semantic_rejection: Option<Error>,
) -> Result<(), Error> {
    if actual == requested {
        Ok(())
    } else if let Some(error) = semantic_rejection {
        Err(error)
    } else {
        Err(Error::Protocol(ProtocolError::UnexpectedResponse {
            expected: format!("{requested} as {setting}"),
            actual: actual.to_string().into_bytes(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Expects a complete `enter_if_tap`: the check for VFO mode, the seven old
    /// settings, the new ones, and the output.
    fn queue_enter_script(mock: &mut MockTransport) {
        queue_snapshot(mock);
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"DL 1\r", b"DL 1\r");
        mock.expect(b"DL\r", b"DL 1\r");
        mock.expect(b"SF 1,0\r", b"SF 1,0\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"MD 1,4\r", b"MD 1,4\r");
        mock.expect(b"MD 1\r", b"MD 1,4\r");
        mock.expect(b"SQ 1,0\r", b"SQ 1,0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,0\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
    }

    fn queue_snapshot(mock: &mut MockTransport) {
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
    }

    fn usb_if_config() -> IfTapConfig {
        IfTapConfig::new(OperatingMode::Usb)
            .unwrap_or_else(|_| unreachable!("USB is an analog IF-tap mode"))
            .with_step(StepSize::Hz5000)
    }

    fn detached_saved_state(frequency: Frequency) -> Result<IfTapSavedState, Error> {
        detached_saved_state_with_step(frequency, StepSize::Hz5000)
    }

    fn detached_saved_state_with_step(
        frequency: Frequency,
        step: StepSize,
    ) -> Result<IfTapSavedState, Error> {
        Ok(IfTapSavedState {
            lease: Arc::new(()),
            active_band: Band::A,
            band_mode: BandMode::Dual,
            output: UsbAudioOutput::Audio,
            squelch: SquelchLevel::new(2)?,
            operating_mode: OperatingMode::Fm,
            band_b_frequency: frequency,
            step,
        })
    }

    #[test]
    fn configuration_rejects_digital_voice_and_repeater_modes() {
        for mode in [OperatingMode::Dv, OperatingMode::Dr] {
            assert!(
                matches!(IfTapConfig::new(mode), Err(ValidationError::IfTapDigitalMode { mode: actual }) if actual == mode),
                "digital mode {mode} must fail before I/O"
            );
        }
    }

    fn all_by_hand(saved: &IfTapSavedState) -> Vec<String> {
        let steps = saved.restore_steps().into_iter();
        steps.filter_map(|step| saved.by_hand(step)).collect()
    }

    #[test]
    fn every_old_value_can_be_set_at_the_radio() -> TestResult {
        let mut saved =
            detached_saved_state_with_step(Frequency::new(145_012_500), StepSize::Hz12500)?;
        assert_eq!(
            all_by_hand(&saved),
            [
                "Set Menu 102 to AF.",
                "Select Band B, press [VFO], [F], then [PF2], choose 12.5 kHz, and press [A/B].",
                "Select Band B, press [VFO], then [ENT], and enter 145.0125 MHz.",
                "Select Band B, press [F], then [MONI], choose 2, and press [ENT].",
                "Select Band B, and press [MODE] until the display shows FM.",
                "Press [F], then [A/B], until both bands are shown.",
                "Press [A/B] until Band A is selected.",
            ]
        );

        saved.active_band = Band::B;
        saved.band_mode = BandMode::Single;
        saved.output = UsbAudioOutput::Detect;
        saved.squelch = SquelchLevel::OPEN;
        saved.operating_mode = OperatingMode::CwReverse;
        assert_eq!(
            all_by_hand(&saved),
            [
                "Select Band B, press [VFO], [F], then [PF2], choose 12.5 kHz, and press [A/B].",
                "Select Band B, press [VFO], then [ENT], and enter 145.0125 MHz.",
                "Select Band B, press [F], then [MONI], choose 0, and press [ENT].",
                "Select Band B, press [MODE] until the display shows CW, and set Menu 171 to \
                 Reverse.",
                "Press [F], then [A/B], until one band is shown.",
                "Press [A/B] until Band B is selected.",
                "Set Menu 102 to Detect.",
            ],
            "the received sound was not selected before"
        );
        assert_eq!(saved.by_hand(IfTapRestoreStep::MatchSnapshot), None);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_entry_retains_the_original_snapshot_before_the_first_write() -> TestResult {
        let mut mock = MockTransport::new();
        queue_snapshot(&mut mock);
        mock.expect_hang(b"BC 1\r");
        let mut radio = Radio::new(mock);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                radio.enter_if_tap(usb_if_config())
            )
            .await
            .is_err(),
            "entry must remain suspended at the first configuration exchange"
        );
        let saved = radio
            .pending_if_tap_state()
            .ok_or("cancelled entry lost its original settings")?;
        assert_eq!(saved.active_band, Band::A);
        assert_eq!(saved.step, StepSize::Hz12500);
        assert_eq!(saved.band_b_frequency().as_hz(), 145_000_000);
        assert!(radio.cat_recovery_required());
        let writes = radio.transport.writes().len();
        let next = radio.enter_if_tap(usb_if_config()).await;
        assert!(
            matches!(next, Err(IfTapEnterError { source, .. }) if matches!(*source, Error::IfTapRestorePending)),
            "a second entry must retain the first snapshot"
        );
        assert_eq!(radio.transport.writes().len(), writes);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn snapshots_from_another_radio_are_refused_before_any_io() -> TestResult {
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        let mut radio = Radio::new(MockTransport::new());
        radio.if_tap_saved = Some(detached_saved_state(Frequency::new(145_000_000))?);
        let retune = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await;
        assert!(
            matches!(retune, Err(Error::IfTapSnapshotMismatch)),
            "{retune:?}"
        );
        let report = radio.restore_if_tap(saved).await;
        assert!(
            matches!(
                report.failures(),
                [(
                    IfTapRestoreStep::MatchSnapshot,
                    Error::IfTapSnapshotMismatch
                )]
            ),
            "{report:?}"
        );
        assert!(radio.pending_if_tap_state().is_some());
        assert_eq!(radio.transport.writes(), Vec::<Vec<u8>>::new());
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn retuning_refuses_a_fresh_non_vfo_context_before_changing_output() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,1\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());
        let result = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await;
        assert!(
            matches!(
                result,
                Err(Error::VfoTuningRequired {
                    band: Band::B,
                    current: TuningMode::Memory
                })
            ),
            "{result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn retuning_reselects_and_verifies_band_b_before_stepping() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());
        assert_eq!(
            radio
                .retune_if_tap(
                    &saved,
                    Frequency::new(145_005_000),
                    UsbAudioOutput::IntermediateFrequency
                )
                .await?
                .as_hz(),
            145_005_000
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn enter_saves_configures_and_proves_engagement() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        let mut radio = Radio::new(mock);

        let session = radio.enter_if_tap(usb_if_config()).await?;
        assert_eq!(
            session.saved_state(),
            &IfTapSavedState {
                lease: Arc::new(()),
                active_band: Band::A,
                band_mode: BandMode::Dual,
                output: UsbAudioOutput::Audio,
                squelch: SquelchLevel::new(2)?,
                operating_mode: OperatingMode::Fm,
                band_b_frequency: Frequency::new(145_000_000),
                step: StepSize::Hz12500,
            }
        );
        let saved = session.into_saved_state();
        assert_eq!(saved.band_b_frequency().as_hz(), 145_000_000);
        assert_eq!(saved.step, StepSize::Hz12500);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn a_squelch_level_and_the_detector_signal_can_be_chosen() -> TestResult {
        let mut mock = MockTransport::new();
        queue_snapshot(&mut mock);
        for exchange in [
            [b"BC 1\r".as_slice(), b"BC 1\r"],
            [b"BC\r", b"BC 1\r"],
            [b"DL 1\r", b"DL 1\r"],
            [b"DL\r", b"DL 1\r"],
            [b"MD 1,4\r", b"MD 1,4\r"],
            [b"MD 1\r", b"MD 1,4\r"],
            [b"SQ 1,3\r", b"SQ 1,3\r"],
            [b"SQ 1\r", b"SQ 1,3\r"],
            [b"IO 2\r", b"IO 2\r"],
            [b"IO\r", b"IO 2\r"],
        ] {
            let [command, reply] = exchange;
            mock.expect(command, reply);
        }
        let mut radio = Radio::new(mock);
        let config = IfTapConfig::new(OperatingMode::Usb)?
            .with_squelch(SquelchLevel::new(3)?)
            .with_detect_output();
        assert_eq!(config.output(), UsbAudioOutput::Detect, "the output");
        let _saved = radio.enter_if_tap(config).await?.into_saved_state();
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn default_config_restores_step_mutated_through_the_live_session() -> TestResult {
        let mut mock = MockTransport::new();
        // The step is read, 12.5 kHz, but not set: the configuration has none.
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"DL 1\r", b"DL 1\r");
        mock.expect(b"DL\r", b"DL 1\r");
        mock.expect(b"MD 1,4\r", b"MD 1,4\r");
        mock.expect(b"MD 1\r", b"MD 1,4\r");
        mock.expect(b"SQ 1,0\r", b"SQ 1,0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,0\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");

        // The caller sets a step of 5 kHz. The target must be a whole number of these
        // steps away, and of the old ones from the old frequency.
        mock.expect(b"SF 1,0\r", b"SF 1,0\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        for frequency in [
            145_005_000,
            145_010_000,
            145_015_000,
            145_020_000,
            145_025_000,
        ] {
            mock.expect(b"UP\r", b"UP\r");
            mock.expect(b"FQ 1\r", format!("FQ 1,{frequency:010}\r").as_bytes());
        }
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");

        // The old step is set first, because the way back needs it.
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145012500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");

        let mut radio = Radio::new(mock);
        let mut session = radio
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
            .await?;
        assert_eq!(session.saved_state().step, StepSize::Hz12500);

        session.set_step(StepSize::Hz5000).await?;
        let landed = session
            .step_to_frequency(Frequency::new(145_025_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_025_000);

        let report = session.exit().await;
        assert!(
            report.is_complete(),
            "default entry must restore a caller-mutated step and frequency: {report:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn enter_refuses_non_vfo_tuning_before_any_mutation() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,1\r");
        let mut radio = Radio::new(mock);

        let result = radio.enter_if_tap(usb_if_config()).await;
        let Err(error) = result else {
            return Err("memory tuning mode must refuse the IF tap".into());
        };
        assert!(
            matches!(
                *error.source,
                Error::VfoTuningRequired {
                    band: Band::B,
                    current: TuningMode::Memory
                }
            ),
            "unexpected enter error: {error:?}"
        );
        assert!(
            error.rollback.is_complete(),
            "nothing was mutated, so the rollback must be trivially complete"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn enter_rolls_back_already_applied_settings_on_failure() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        // The radio refuses the display of a single band. Everything must be set back,
        // in the order of `IfTapRestoreStep`.
        mock.expect(b"DL 1\r", b"?\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let result = radio.enter_if_tap(usb_if_config()).await;
        let Err(error) = result else {
            return Err("a rejected configure write must fail enter".into());
        };
        assert!(
            matches!(*error.source, Error::CommandRejected { .. }),
            "unexpected enter error: {error:?}"
        );
        assert!(
            error.rollback.is_complete(),
            "rollback must restore every saved setting: {error:?}"
        );
        assert!(
            error.snapshot.is_none(),
            "a complete rollback must not retain the snapshot: {error:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn rejected_first_configure_write_proves_unchanged_snapshot_on_rollback() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");

        // The radio refuses the first setting, and its active band is still the old
        // one.
        mock.expect(b"BC 1\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");

        // A refused setting counts as set back only if the radio then returns the old
        // value.
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"N\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"N\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"N\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");

        let mut radio = Radio::new(mock);
        let result = radio.enter_if_tap(usb_if_config()).await;
        let Err(error) = result else {
            return Err("the unavailable configure write must still refuse IF-DSP".into());
        };
        assert!(
            matches!(*error.source, Error::NotAvailableInCurrentMode { .. }),
            "unexpected configure failure: {error:?}"
        );
        assert!(
            error.rollback.is_complete(),
            "readback-proved saved values must complete rollback: {error:?}"
        );
        assert!(
            error.snapshot.is_none(),
            "a fully proved rollback must not reserve a stale snapshot"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn enter_rolls_back_when_setter_echoes_but_readback_disagrees() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");

        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 0\r");

        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let result = radio.enter_if_tap(usb_if_config()).await;
        let Err(error) = result else {
            return Err("an unconfirmed active-band write must fail enter".into());
        };
        assert!(
            matches!(
                *error.source,
                Error::Protocol(ProtocolError::UnexpectedResponse { .. })
            ),
            "an echoed setter must not substitute for independent readback: {error:?}"
        );
        assert!(
            error.rollback.is_complete(),
            "the independently detected mismatch must still roll back cleanly: {error:?}"
        );
        assert!(
            error.snapshot.is_none(),
            "complete rollback must consume the retained snapshot"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn incomplete_rollback_retains_the_snapshot_for_retry() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        // The radio refuses the display of a single band, and then the old squelch
        // level.
        mock.expect(b"DL 1\r", b"?\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"?\r");
        mock.expect(b"SQ 1\r", b"SQ 1,0\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let result = radio.enter_if_tap(usb_if_config()).await;
        let Err(error) = result else {
            return Err("a rejected configure write must fail enter".into());
        };
        assert!(!error.rollback.is_complete());
        let snapshot = error
            .snapshot
            .ok_or("an incomplete rollback must retain the snapshot for retry")?;
        assert_eq!(snapshot.step, StepSize::Hz12500);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn exit_restores_in_the_hardware_required_order() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        // The order of `IfTapRestoreStep`. The old output was the received sound, so it
        // is not selected again at the end.
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let session = radio.enter_if_tap(usb_if_config()).await?;
        let report = session.exit().await;
        assert!(report.is_complete(), "restore must complete: {report:?}");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn restore_continues_past_a_rejected_step() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"?\r");
        mock.expect(b"SQ 1\r", b"SQ 1,0\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let session = radio.enter_if_tap(usb_if_config()).await?;
        let report = session.exit().await;
        assert!(!report.is_complete());
        assert!(
            matches!(
                report.failures(),
                [(IfTapRestoreStep::Squelch, Error::CommandRejected { .. })]
            ),
            "exactly the squelch step must fail: {report:?}"
        );
        assert!(
            report.not_attempted().is_empty(),
            "a semantic rejection must not abort the remaining steps: {report:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn restore_reports_echoed_write_when_independent_readback_disagrees() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let session = radio.enter_if_tap(usb_if_config()).await?;
        let report = session.exit().await;

        let [(IfTapRestoreStep::StepSize, error)] = report.failures() else {
            return Err(format!("only the step has another value: {report:?}").into());
        };
        assert_eq!(
            error.to_string(),
            "expected 12.5 kHz as step of Band B, got \"5.0 kHz\"",
            "the message names both values and the setting"
        );
        assert!(
            report.not_attempted().is_empty(),
            "a semantic readback mismatch must not skip later restore steps: {report:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_to_frequency_drops_the_tap_steps_verifies_and_re_engages() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145015000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145020000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let landed = session
            .step_to_frequency(Frequency::new(145_025_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_025_000);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_to_frequency_retries_a_swallowed_step() -> TestResult {
        // The radio can confirm a step without moving the VFO. The library must notice
        // this and repeat the step.
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145015000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145020000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let landed = session
            .step_to_frequency(Frequency::new(145_025_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_025_000);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_to_frequency_fails_closed_after_persistent_stalls() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        for _ in 0..MAX_RETUNE_STALLS {
            mock.expect(b"UP\r", b"UP\r");
            mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        }
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let result = session.step_to_frequency(Frequency::new(145_025_000)).await;
        assert!(
            matches!(
                result,
                Err(Error::RetuneNotVerified { actual, .. }) if actual.as_hz() == 145_000_000
            ),
            "a persistently stalled walk must fail closed: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn retune_if_tap_works_with_a_detached_snapshot() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());

        let landed = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await?;
        assert_eq!(landed.as_hz(), 145_005_000);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn same_frequency_retune_still_proves_if_output_engagement() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 0\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());

        let result = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await;

        assert!(
            matches!(
                result,
                Err(Error::IfTapNotEngaged {
                    requested: UsbAudioOutput::IntermediateFrequency,
                    actual: UsbAudioOutput::Audio,
                })
            ),
            "same-frequency retunes must fail closed when IF readback disagrees: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn retune_rejects_a_target_that_cannot_be_restored_on_the_saved_raster() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state_with_step(Frequency::new(145_000_000), StepSize::Hz12500)?;
        radio.if_tap_saved = Some(saved.clone());

        let result = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await;

        assert!(
            matches!(
                result,
                Err(Error::RetuneOffStep {
                    step: StepSize::Hz12500,
                    ..
                })
            ),
            "a target off the restore raster must be rejected before output changes: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn restore_applies_the_saved_step_before_walking_the_saved_frequency() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145012500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state_with_step(Frequency::new(145_000_000), StepSize::Hz12500)?;
        radio.if_tap_saved = Some(saved.clone());

        let report = radio.restore_if_tap(saved.clone()).await;

        assert!(
            report.is_complete(),
            "frequency restore on the saved raster must complete: {report:?}"
        );
        assert!(radio.pending_if_tap_state().is_none());
        let stale = radio.restore_if_tap(saved).await;
        assert!(
            matches!(
                stale.failures(),
                [(
                    IfTapRestoreStep::MatchSnapshot,
                    Error::IfTapSnapshotMismatch
                )]
            ),
            "completed restoration must invalidate old snapshots: {stale:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn restore_reselects_band_b_before_frequency_steps() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145012500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state_with_step(Frequency::new(145_000_000), StepSize::Hz12500)?;
        radio.if_tap_saved = Some(saved.clone());

        let report = radio.restore_if_tap(saved).await;

        assert!(
            report.is_complete(),
            "restore must target Band B even when another band was active: {report:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn restore_stops_after_a_malformed_response_poisons_cat() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"IO 0\r", b"IO invalid\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());

        let report = radio.restore_if_tap(saved).await;

        assert!(
            matches!(
                report.failures(),
                [(IfTapRestoreStep::ForceAudioOutput, Error::Protocol(_))]
            ),
            "the malformed matching response must be the sole attempted failure: {report:?}"
        );
        assert_eq!(
            report.not_attempted(),
            &[
                IfTapRestoreStep::StepSize,
                IfTapRestoreStep::Frequency,
                IfTapRestoreStep::Squelch,
                IfTapRestoreStep::OperatingMode,
                IfTapRestoreStep::BandMode,
                IfTapRestoreStep::ActiveBand,
            ],
            "no command may follow an ambiguous CAT boundary"
        );
        assert!(radio.cat_recovery_required());
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn detached_repeated_retunes_cannot_outgrow_restore_bound() -> TestResult {
        let mut mock = MockTransport::new();

        // One step away from the old frequency.
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");

        // This target is 1,000 steps from the present frequency, but 1,001 from the old
        // one: the way back would be too long. It must be refused before the output
        // changes.
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        let mut radio = Radio::new(mock);
        let saved = detached_saved_state(Frequency::new(145_000_000))?;
        radio.if_tap_saved = Some(saved.clone());

        let first = radio
            .retune_if_tap(
                &saved,
                Frequency::new(145_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await?;
        assert_eq!(first.as_hz(), 145_005_000);

        let result = radio
            .retune_if_tap(
                &saved,
                Frequency::new(150_005_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await;
        assert!(
            matches!(
                result,
                Err(Error::RetuneSpanTooLarge {
                    steps_required: 1_001,
                    maximum: MAX_RETUNE_STEPS,
                })
            ),
            "a short second walk must not strand restore beyond its bound: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn retuned_session_restores_original_frequency_with_verified_steps() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);

        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145015000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145020000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");

        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145012500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let landed = session
            .step_to_frequency(Frequency::new(145_025_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_025_000);

        let report = session.exit().await;
        assert!(
            report.is_complete(),
            "the original frequency and settings must all restore: {report:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_to_frequency_rejects_off_step_targets_before_any_write() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let result = session.step_to_frequency(Frequency::new(145_012_300)).await;
        assert!(
            matches!(
                result,
                Err(Error::RetuneOffStep {
                    step: StepSize::Hz5000,
                    ..
                })
            ),
            "an off-step target must be refused: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_to_frequency_bounds_the_walk() -> TestResult {
        let mut mock = MockTransport::new();
        queue_enter_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        let mut radio = Radio::new(mock);

        let mut session = radio.enter_if_tap(usb_if_config()).await?;
        let result = session.step_to_frequency(Frequency::new(245_000_000)).await;
        assert!(
            matches!(
                result,
                Err(Error::RetuneSpanTooLarge {
                    steps_required: 20_000,
                    maximum: MAX_RETUNE_STEPS,
                })
            ),
            "a 20,000-step walk must be refused: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }
}
