//! Direct VFO tuning, verified stepping and memory recall.
//!
//! [`Radio::direct_tune`] leaves the active band selected and checks the
//! complete VFO record. [`Radio::step_tune`] selects the target band and
//! verifies each step. Memory recall switches tuning mode as needed.

use crate::error::{Error, ProtocolError};
use crate::types::{
    Band, ChannelDisplayName, Frequency, OperatingMode, RegularChannel, StepSize, TuningMode,
};
use kenwood_transport::Transport;

use super::Radio;

mod direct;
pub use direct::{DirectTuneError, DirectTuneReceipt};

/// Upper bound on successful UP/DW frequency steps in one verified walk.
pub const MAX_RETUNE_STEPS: u32 = 1_000;

/// Consecutive verified-as-unmoved steps after which a walk fails closed.
///
/// A stalled walk means the radio is acknowledging step commands without
/// acting on them (or something else owns the VFO); retrying forever would
/// hide that.
pub const MAX_RETUNE_STALLS: u8 = 5;

/// Check that `target` is a whole, bounded number of steps from `current`.
pub(crate) const fn preflight_walk(
    current: Frequency,
    target: Frequency,
    step: StepSize,
) -> Result<(), Error> {
    let step_hz = step.as_hz();
    let span = current.as_hz().abs_diff(target.as_hz());
    if !span.is_multiple_of(step_hz) {
        return Err(Error::RetuneOffStep {
            current,
            target,
            step,
        });
    }
    let steps_required = span / step_hz;
    if steps_required > MAX_RETUNE_STEPS {
        return Err(Error::RetuneSpanTooLarge {
            steps_required,
            maximum: MAX_RETUNE_STEPS,
        });
    }
    Ok(())
}

impl<T: Transport> Radio<T> {
    /// Step the band's VFO to `target` with individually verified UP/DW
    /// steps.
    ///
    /// Checks the tuning mode, frequency and required step count before
    /// selecting an inactive band. UP/DW act on the active band, so the
    /// method checks the selected VFO again before stepping. A band already
    /// at the target is still selected.
    ///
    /// Reads the frequency after every step and retries an acknowledged
    /// step that left the frequency unchanged. The walk stops after
    /// [`MAX_RETUNE_STALLS`] consecutive steps with no movement.
    /// For Band B DV at 223 MHz use [`Self::direct_tune_223`] to preserve
    /// the saved mode. Elsewhere this operation verifies frequency only.
    /// Errors and cancellation leave any band change and completed steps
    /// in effect.
    ///
    /// Returns the verified frequency.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::Radio;
    /// # use kenwood_thd75::transport::SerialTransport;
    /// # use kenwood_thd75::types::{Band, Frequency};
    /// # async fn example() -> Result<(), kenwood_thd75::error::Error> {
    /// let transport = SerialTransport::open("/dev/cu.usbmodem1234")?;
    /// let mut radio = Radio::new(transport);
    ///
    /// // Band B must be in VFO tuning mode; the walk verifies every step.
    /// let landed = radio
    ///     .step_tune(Band::B, Frequency::from_mhz_str("145.240")?)
    ///     .await?;
    /// println!("landed on {landed}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Error::VfoTuningRequired`] when the band is not in VFO
    /// tuning mode, [`Error::RetuneOffStep`] when `target` is not a whole
    /// number of tuning steps away, [`Error::RetuneSpanTooLarge`] beyond
    /// [`MAX_RETUNE_STEPS`] steps, and [`Error::RetuneNotVerified`] when the
    /// walk stalls or moves without verified progress toward the target.
    /// Returns [`Error::RetuneNeedsModeCheck`] before stepping Band B in
    /// DV across any part of the 223.000 through 223.060 MHz interval.
    pub async fn step_tune(&mut self, band: Band, target: Frequency) -> Result<Frequency, Error> {
        if self.get_band().await? != band {
            let current = self.vfo_frequency(band).await?;
            if current != target {
                let step = self.get_step_size(band).await?;
                preflight_walk(current, target, step)?;
                self.check_walk_mode(band, current, target).await?;
            }
            self.set_band(band).await?;
        }
        let current = self.vfo_frequency(band).await?;
        if current == target {
            return Ok(current);
        }
        let step = self.get_step_size(band).await?;
        self.check_walk_mode(band, current, target).await?;
        self.verified_step_walk(band, current, target, step).await
    }

    async fn check_walk_mode(
        &mut self,
        band: Band,
        current: Frequency,
        target: Frequency,
    ) -> Result<(), Error> {
        if band == Band::B
            && current.min(target).as_hz() <= 223_060_000
            && current.max(target).as_hz() >= 223_000_000
            && self.get_operating_mode(band).await? == OperatingMode::Dv
        {
            return Err(Error::RetuneNeedsModeCheck);
        }
        Ok(())
    }

    /// Read the frequency only after verifying that the band is in VFO mode.
    async fn vfo_frequency(&mut self, band: Band) -> Result<Frequency, Error> {
        let tuning_mode = self.get_tuning_mode(band).await?;
        if tuning_mode != TuningMode::Vfo {
            return Err(Error::VfoTuningRequired {
                band,
                current: tuning_mode,
            });
        }
        self.get_frequency(band).await
    }

    /// The shared verified walk: one step, one readback, stall and progress
    /// validation.
    pub(crate) async fn verified_step_walk(
        &mut self,
        band: Band,
        mut current: Frequency,
        target: Frequency,
        step: StepSize,
    ) -> Result<Frequency, Error> {
        let step_hz = step.as_hz();
        preflight_walk(current, target, step)?;
        let mut consecutive_stalls: u8 = 0;
        while current != target {
            let remaining = current.as_hz().abs_diff(target.as_hz());
            if !remaining.is_multiple_of(step_hz) {
                return Err(Error::RetuneOffStep {
                    current,
                    target,
                    step,
                });
            }
            if target.as_hz() > current.as_hz() {
                self.frequency_up_blind().await?;
            } else {
                self.frequency_down_blind().await?;
            }
            let landed = self.get_frequency(band).await?;
            if landed == current {
                consecutive_stalls = consecutive_stalls.saturating_add(1);
                if consecutive_stalls >= MAX_RETUNE_STALLS {
                    return Err(Error::RetuneNotVerified {
                        requested: target,
                        actual: landed,
                    });
                }
            } else {
                let landed_remaining = landed.as_hz().abs_diff(target.as_hz());
                if landed_remaining >= remaining {
                    return Err(Error::RetuneNotVerified {
                        requested: target,
                        actual: landed,
                    });
                }
                consecutive_stalls = 0;
            }
            current = landed;
        }
        Ok(current)
    }

    /// Tune a band to a memory channel by number.
    ///
    /// Reads the channel record (ME) and checks the live tuning mode (VM)
    /// before recalling the channel (MR). If needed, the method switches
    /// the band to memory mode. That change remains in effect if recall
    /// fails or the caller cancels the operation.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyMemoryChannel`] if the record reports a receive
    /// frequency of zero. Propagates errors from the channel read, mode
    /// check, mode change and recall.
    pub async fn tune_channel(&mut self, band: Band, channel: RegularChannel) -> Result<(), Error> {
        tracing::info!(?band, %channel, "tuning to memory channel");

        let ch_data = self.get_regular_channel_record(channel).await?;
        if ch_data.channel.receive_frequency.as_hz() == 0 {
            tracing::warn!(%channel, "channel is empty (frequency is 0 Hz)");
            return Err(Error::EmptyMemoryChannel { channel });
        }

        if self.get_tuning_mode(band).await? != TuningMode::Memory {
            self.set_tuning_mode(band, TuningMode::Memory).await?;
        }
        self.recall_channel(band, channel).await
    }

    /// Find a memory channel number by its display name.
    ///
    /// Searches all channel names for a match and returns the channel
    /// number. Does **not** tune the radio to that channel. MCP exit resets
    /// USB, so this method waits for re-enumeration and proves CAT identity
    /// before returning. The returned value can be passed directly to
    /// [`Radio::tune_channel`](Radio::tune_channel).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] with [`ProtocolError::UnexpectedResponse`]
    /// if no channel with the given name is found. Returns transport/protocol
    /// errors on communication failure.
    ///
    /// This method temporarily enters MCP programming mode and restores a
    /// qualified CAT session before it returns.
    pub async fn find_channel_by_name_via_mcp(
        &mut self,
        name: &ChannelDisplayName,
    ) -> Result<RegularChannel, Error> {
        tracing::info!(name = %name, "searching for regular channel by name");

        // Read all channel names via programming mode.
        let names = self.read_channel_names().await?;

        // Find a matching channel (skip empty names).
        let found = names
            .iter()
            .enumerate()
            .find(|(_, candidate)| !candidate.is_empty() && *candidate == name);

        let (channel_num, _) = found.ok_or_else(|| {
            Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: format!("channel named {name:?}"),
                actual: b"no matching channel found".to_vec(),
            })
        })?;

        let channel_number = u16::try_from(channel_num).map_err(|_| {
            Error::Protocol(ProtocolError::FieldParse {
                command: "find_channel_by_name_via_mcp".into(),
                field: "channel".into(),
                detail: format!("channel index {channel_num} exceeds u16 range"),
            })
        })?;
        let channel = RegularChannel::new(channel_number)?;

        tracing::info!(channel = channel.as_raw(), name = %name, "found channel by name");

        // Searching and tuning remain separate operations so callers decide
        // which receiver band should recall the matching regular channel.
        Ok(channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn tune_channel_switches_after_cached_memory_mode_changes_to_vfo() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 0\r", b"VM 0,1\r");
        mock.expect(
            b"ME 021\r",
            b"ME 021,0146520000,0000600000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
        );
        mock.expect(b"VM 0\r", b"VM 0,0\r");
        mock.expect(b"VM 0,1\r", b"VM 0,1\r");
        mock.expect(b"MR 0,021\r", b"MR 0,021\r");

        let mut radio = Radio::new(mock);
        assert_eq!(radio.get_tuning_mode(Band::A).await?, TuningMode::Memory);
        radio
            .tune_channel(Band::A, RegularChannel::new(21)?)
            .await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn tune_channel_skips_mode_write_after_cached_vfo_changes_to_memory() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 0\r", b"VM 0,0\r");
        mock.expect(
            b"ME 005\r",
            b"ME 005,0440000000,0005000000,5,2,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
        );
        mock.expect(b"VM 0\r", b"VM 0,1\r");
        mock.expect(b"MR 0,005\r", b"MR 0,005\r");

        let mut radio = Radio::new(mock);
        assert_eq!(radio.get_tuning_mode(Band::A).await?, TuningMode::Vfo);
        radio.tune_channel(Band::A, RegularChannel::new(5)?).await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn dv_walk_at_223_stops_before_selection_or_motion() {
        for selected in [b"BC 0\r", b"BC 1\r"] {
            let mut mock = MockTransport::new();
            mock.expect(b"BC\r", selected);
            mock.expect(b"VM 1\r", b"VM 1,0\r");
            mock.expect(b"FQ 1\r", b"FQ 1,0223020000\r");
            mock.expect(b"SF 1\r", b"SF 1,7\r");
            mock.expect(b"MD 1\r", b"MD 1,1\r");
            let mut radio = Radio::new(mock);
            let result = radio.step_tune(Band::B, Frequency::new(223_040_000)).await;
            assert!(
                matches!(result, Err(Error::RetuneNeedsModeCheck)),
                "{result:?}"
            );
            radio.transport.assert_complete();
        }
    }

    #[tokio::test]
    async fn step_tune_walks_the_active_band_vfo_with_verified_steps() -> TestResult {
        use crate::types::Frequency;
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        let mut radio = Radio::new(mock);
        let landed = radio
            .step_tune(Band::B, Frequency::new(145_005_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_005_000);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_tune_selects_and_checks_an_already_tuned_band() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        let mut radio = Radio::new(mock);
        let landed = radio
            .step_tune(Band::B, Frequency::new(145_000_000))
            .await?;
        assert_eq!(landed.as_hz(), 145_000_000);
        radio.transport.assert_complete();
        Ok(())
    }

    fn inactive_vfo() -> MockTransport {
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock
    }

    #[tokio::test]
    async fn step_tune_rechecks_the_start_frequency_after_selecting_a_band() -> TestResult {
        let mut mock = inactive_vfo();
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145005000\r");
        let mut radio = Radio::new(mock);
        let target = Frequency::new(145_005_000);
        assert_eq!(radio.step_tune(Band::B, target).await?, target);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn step_tune_rejects_an_off_step_target_before_switching() {
        let mut radio = Radio::new(inactive_vfo());
        let result = radio.step_tune(Band::B, Frequency::new(145_000_001)).await;
        assert!(
            matches!(result, Err(Error::RetuneOffStep { .. })),
            "{result:?}"
        );
        radio.transport.assert_complete();
    }

    #[tokio::test]
    async fn step_tune_rejects_an_oversized_walk_before_switching() {
        let mut radio = Radio::new(inactive_vfo());
        let result = radio.step_tune(Band::B, Frequency::new(150_005_000)).await;
        assert!(
            matches!(result, Err(Error::RetuneSpanTooLarge { .. })),
            "{result:?}"
        );
        radio.transport.assert_complete();
    }

    #[tokio::test]
    async fn step_tune_refuses_non_vfo_tuning_before_switching_bands() {
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"VM 1\r", b"VM 1,1\r");
        let mut radio = Radio::new(mock);
        let result = radio.step_tune(Band::B, Frequency::new(145_000_000)).await;
        assert!(
            matches!(
                result,
                Err(Error::VfoTuningRequired {
                    band: Band::B,
                    current: TuningMode::Memory
                })
            ),
            "memory tuning mode must refuse stepped tuning: {result:?}"
        );
        radio.transport.assert_complete();
    }

    #[tokio::test]
    async fn verified_step_walk_rejects_wrong_direction() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0144995000\r");
        let mut radio = Radio::new(mock);

        let result = radio
            .verified_step_walk(
                Band::B,
                Frequency::new(145_000_000),
                Frequency::new(145_010_000),
                StepSize::Hz5000,
            )
            .await;

        assert!(
            matches!(
                result,
                Err(Error::RetuneNotVerified { requested, actual })
                    if requested.as_hz() == 145_010_000
                        && actual.as_hz() == 144_995_000
            ),
            "movement away from the target must fail immediately: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn verified_step_walk_rejects_a_nonprogressing_frequency_jump() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145100000\r");
        let mut radio = Radio::new(mock);

        let result = radio
            .verified_step_walk(
                Band::B,
                Frequency::new(145_000_000),
                Frequency::new(145_010_000),
                StepSize::Hz5000,
            )
            .await;

        assert!(
            matches!(
                result,
                Err(Error::RetuneNotVerified { requested, actual })
                    if requested.as_hz() == 145_010_000
                        && actual.as_hz() == 145_100_000
            ),
            "a jump farther from the target must fail immediately: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn verified_step_walk_rejects_overshoot_before_it_can_oscillate() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145010000\r");
        let mut radio = Radio::new(mock);

        let result = radio
            .verified_step_walk(
                Band::B,
                Frequency::new(145_000_000),
                Frequency::new(145_005_000),
                StepSize::Hz5000,
            )
            .await;

        assert!(
            matches!(
                result,
                Err(Error::RetuneNotVerified { requested, actual })
                    if requested.as_hz() == 145_005_000
                        && actual.as_hz() == 145_010_000
            ),
            "an equal-distance overshoot must fail before UP and DW can alternate: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn maximum_span_survives_a_swallowed_step() -> TestResult {
        let start = Frequency::new(145_000_000);
        let target = Frequency::new(150_000_000);
        let step = StepSize::Hz5000;
        let mut mock = MockTransport::new();

        mock.expect(b"UP\r", b"UP\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        for index in 1..=MAX_RETUNE_STEPS {
            mock.expect(b"UP\r", b"UP\r");
            let frequency = start.as_hz() + index * step.as_hz();
            let response = format!("FQ 1,{frequency:010}\r");
            mock.expect(b"FQ 1\r", response.as_bytes());
        }
        let mut radio = Radio::new(mock);

        assert_eq!(
            radio
                .verified_step_walk(Band::B, start, target, step)
                .await?,
            target
        );
        radio.transport.assert_complete();
        Ok(())
    }
}
