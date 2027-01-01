//! The IF output of the radio, as a session sets it up and ends it.
//!
//! `Radio::enter_if_tap`, `retune_if_tap` and `restore_if_tap` do the work.
//! This module chooses the settings and turns their reports into text.

use kenwood_thd75::radio::automation::AutomationSession;
use kenwood_thd75::radio::if_tap::IfTapRestoreReport;
use kenwood_thd75::types::{Frequency, OperatingMode, StepSize, UsbAudioOutput};
use kenwood_thd75::{Error, IfTapConfig, IfTapSavedState, Radio};
use kenwood_transport::Transport;

/// Where the receive frequency lies in the audio of the radio.
pub(crate) const IF_CENTER_HZ: u32 = 12_000;

/// The settings that the radio had before.
#[derive(Debug, Clone)]
pub(crate) struct SavedIfDspRadioState {
    if_tap: IfTapSavedState,
}

impl SavedIfDspRadioState {
    /// Return the frequency that Band B had before.
    pub(crate) const fn band_b_frequency_hz(&self) -> u32 {
        self.if_tap.band_b_frequency().as_hz()
    }
}

/// The settings that could not be put back.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct IfDspRestoreReport {
    pub(crate) failed_steps: Vec<String>,
}

impl IfDspRestoreReport {
    pub(crate) fn is_exact(&self) -> bool {
        self.failed_steps.is_empty()
    }

    pub(crate) fn summary(&self) -> String {
        if self.is_exact() {
            "the radio has all its settings again".to_owned()
        } else {
            format!("not put back: {}", self.failed_steps.join(", "))
        }
    }
}

/// Why the IF output could not be turned on.
#[derive(Debug)]
pub(crate) enum EngageIfDspError {
    /// The radio refuses it in its present mode. All settings are as before.
    CurrentModeUnavailable(String),
    /// A step failed. All settings are as before.
    Clean(String),
    /// A step failed, and not all settings could be put back.
    Dirty {
        detail: String,
        saved: SavedIfDspRadioState,
    },
}

/// Turn the IF output on without an automation session.
#[cfg(test)]
pub(crate) async fn engage_if_dsp_radio<T: Transport>(
    radio: &mut Radio<T>,
) -> Result<SavedIfDspRadioState, EngageIfDspError> {
    let config = IfTapConfig::new(OperatingMode::Usb)
        .map_err(|error| EngageIfDspError::Clean(error.to_string()))?
        .with_step(StepSize::Hz5000);
    map_engage_result(
        radio
            .enter_if_tap(config)
            .await
            .map(kenwood_thd75::IfTapSession::into_saved_state),
    )
}

/// Turn the IF output on.
pub(crate) async fn engage_if_dsp_session<T: Transport>(
    session: &mut AutomationSession<'_, T>,
) -> Result<SavedIfDspRadioState, EngageIfDspError> {
    let config = IfTapConfig::new(OperatingMode::Usb)
        .map_err(|error| EngageIfDspError::Clean(error.to_string()))?
        .with_step(StepSize::Hz5000);
    map_engage_result(session.enter_if_tap(config).await)
}

fn map_engage_result(
    result: Result<IfTapSavedState, kenwood_thd75::IfTapEnterError>,
) -> Result<SavedIfDspRadioState, EngageIfDspError> {
    match result {
        Ok(if_tap) => Ok(SavedIfDspRadioState { if_tap }),
        Err(error) => {
            let current_mode_unavailable = is_current_mode_unavailable(&error.source)
                || error
                    .rollback
                    .failures()
                    .iter()
                    .any(|(_, failure)| is_current_mode_unavailable(failure));
            let rollback = map_report(&error.rollback);
            let detail = if error.rollback.is_complete() {
                format!("{error}; the radio has all its settings again")
            } else {
                format!("{error}; {}", rollback.summary())
            };
            match error.snapshot {
                Some(if_tap) => Err(EngageIfDspError::Dirty {
                    detail,
                    saved: SavedIfDspRadioState { if_tap },
                }),
                None if current_mode_unavailable => {
                    Err(EngageIfDspError::CurrentModeUnavailable(detail))
                }
                None => Err(EngageIfDspError::Clean(detail)),
            }
        }
    }
}

/// Tune Band B to `frequency_hz` without an automation session.
#[cfg(test)]
async fn retune_if_dsp_radio<T: Transport>(
    radio: &mut Radio<T>,
    saved: &SavedIfDspRadioState,
    frequency_hz: u32,
) -> Result<(), String> {
    radio
        .retune_if_tap(
            &saved.if_tap,
            Frequency::new(frequency_hz),
            UsbAudioOutput::IntermediateFrequency,
        )
        .await
        .map(|_landed| ())
        .map_err(|error| format!("could not tune Band B: {error}"))
}

/// Tune Band B to `frequency_hz`.
pub(crate) async fn retune_if_dsp_session<T: Transport>(
    session: &mut AutomationSession<'_, T>,
    saved: &SavedIfDspRadioState,
    frequency_hz: u32,
) -> Result<(), String> {
    session
        .retune_if_tap(
            &saved.if_tap,
            Frequency::new(frequency_hz),
            UsbAudioOutput::IntermediateFrequency,
        )
        .await
        .map(|_landed| ())
        .map_err(|error| format!("could not tune Band B: {error}"))
}

/// Put the settings back without an automation session.
pub(crate) async fn restore_if_dsp_radio<T: Transport>(
    radio: &mut Radio<T>,
    saved: SavedIfDspRadioState,
) -> IfDspRestoreReport {
    map_report(&radio.restore_if_tap(saved.if_tap).await)
}

/// Put the settings back.
pub(crate) async fn restore_if_dsp_session<T: Transport>(
    session: &mut AutomationSession<'_, T>,
    saved: SavedIfDspRadioState,
) -> IfDspRestoreReport {
    map_report(&session.restore_if_tap(saved.if_tap).await)
}

fn map_report(report: &IfTapRestoreReport) -> IfDspRestoreReport {
    let mut failed_steps: Vec<String> = report
        .failures()
        .iter()
        .map(|(step, error)| format!("{step} ({error})"))
        .collect();
    failed_steps.extend(
        report
            .not_attempted()
            .iter()
            .map(|step| format!("{step} (not tried after the connection failed)")),
    );
    IfDspRestoreReport { failed_steps }
}

fn is_current_mode_unavailable(error: &Error) -> bool {
    match error {
        Error::NotAvailableInCurrentMode { .. } => true,
        Error::OperatingModeWriteUnconfirmed {
            rejection,
            readback,
            ..
        } => is_current_mode_unavailable(rejection) || is_current_mode_unavailable(readback),
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Expect the commands that put back what [`queue_engage_script`] changes. The
    /// squelch is read as `squelch` at the end, which was `2`.
    pub(crate) fn queue_restore_script(mock: &mut MockTransport, squelch: u8) {
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", format!("SQ 1,{squelch}\r").into_bytes());
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
    }

    /// Expect the commands that set the IF output up: USB mode, open squelch and
    /// steps of 5 kHz.
    pub(crate) fn queue_engage_script(mock: &mut MockTransport) {
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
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

    #[tokio::test]
    async fn the_former_frequency_is_kept() -> TestResult {
        let mut mock = MockTransport::new();
        queue_engage_script(&mut mock);
        let mut radio = Radio::new(mock);

        let saved = engage_if_dsp_radio(&mut radio)
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(saved.band_b_frequency_hz(), 145_240_000);
        Ok(())
    }

    #[tokio::test]
    async fn a_failure_that_was_undone_says_so() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"DL 1\r", b"?\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let result = engage_if_dsp_radio(&mut radio).await;
        assert!(
            matches!(
                &result,
                Err(EngageIfDspError::Clean(detail))
                    if detail.contains("the radio has all its settings again")
            ),
            "all settings were put back: {result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_refusal_by_the_present_mode_is_an_error_of_its_own() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"N\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SQ 1,2\r", b"N\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"N\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let result = engage_if_dsp_radio(&mut radio).await;
        assert!(
            matches!(
                &result,
                Err(EngageIfDspError::CurrentModeUnavailable(detail))
                    if detail.contains("the radio has all its settings again")
            ),
            "the refusal has an error of its own: {result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_setting_that_could_not_be_put_back_is_named() -> TestResult {
        let mut mock = MockTransport::new();
        queue_engage_script(&mut mock);
        queue_restore_script(&mut mock, 0);
        let mut radio = Radio::new(mock);

        let saved = engage_if_dsp_radio(&mut radio)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let report = restore_if_dsp_radio(&mut radio, saved).await;
        assert!(!report.is_exact());
        assert_eq!(report.failed_steps.len(), 1);
        assert!(
            report.summary().contains("squelch level of Band B"),
            "the failed step must be named: {}",
            report.summary()
        );
        Ok(())
    }

    #[tokio::test]
    async fn after_retuning_the_former_frequency_comes_back() -> TestResult {
        let mut mock = MockTransport::new();
        queue_engage_script(&mut mock);
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145245000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145250000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145255000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145260000\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145265000\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");

        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145265000\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145252500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        let mut radio = Radio::new(mock);

        let saved = engage_if_dsp_radio(&mut radio)
            .await
            .map_err(|error| format!("{error:?}"))?;
        retune_if_dsp_radio(&mut radio, &saved, 145_265_000).await?;
        let report = restore_if_dsp_radio(&mut radio, saved).await;
        assert!(
            report.is_exact(),
            "the adapter must restore the original Band B frequency: {report:?}"
        );
        Ok(())
    }
}
