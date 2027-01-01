//! Tunes a band.
//!
//! | Method | Goes to |
//! | --- | --- |
//! | [`Radio::tune_channel`] | a memory channel |
//! | [`Radio::step_tune`] | a frequency up to 1,000 tuning steps away |
//! | [`Radio::direct_tune`] | a frequency in the same range, on one tested model and firmware |
//! | [`Radio::direct_tune_223`] | a frequency from 223.000 to 223.060 MHz, for Band B in DV |

use crate::error::Error;
use crate::types::{
    Band, ChannelDisplayName, Frequency, OperatingMode, RegularChannel, StepSize, TuningMode,
};
use kenwood_transport::Transport;

use super::Radio;

mod direct;
pub use direct::{DirectTuneError, DirectTuneReceipt};

/// The most steps that one call of [`Radio::step_tune`] makes.
pub const MAX_RETUNE_STEPS: u32 = 1_000;

/// How many steps in a row may leave the frequency unchanged. Then
/// [`Radio::step_tune`] stops with an error.
pub const MAX_RETUNE_STALLS: u8 = 5;

/// Checks that `target` is a whole number of steps away, and not too many.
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
    /// Tunes the VFO of a band step by step (`UP`, `DW`), and returns the frequency
    /// that it reached.
    ///
    /// The band becomes the active one. It must be in VFO mode, and `target` must
    /// be a whole number of its tuning steps away, at most [`MAX_RETUNE_STEPS`].
    /// The frequency is read after each step, and a step that changed nothing is
    /// repeated.
    ///
    /// After an error, or if the future is dropped, the band stays where it is by
    /// then.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::Radio;
    /// # use kenwood_thd75::transport::SerialTransport;
    /// # use kenwood_thd75::types::{Band, Frequency};
    /// # async fn example() -> Result<(), kenwood_thd75::error::Error> {
    /// let transport = SerialTransport::open("/dev/cu.usbmodem101")?;
    /// let mut radio = Radio::new(transport);
    ///
    /// let frequency = Frequency::from_mhz_str("145.240")?;
    /// println!("Band B: {}", radio.step_tune(Band::B, frequency).await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// - [`Error::VfoTuningRequired`]: the band shows a memory channel, the call
    ///   channel or a repeater.
    /// - [`Error::RetuneOffStep`]: `target` is not a whole number of steps away.
    /// - [`Error::RetuneSpanTooLarge`]: `target` is too far away.
    /// - [`Error::RetuneNotVerified`]: [`MAX_RETUNE_STALLS`] steps in a row changed
    ///   nothing, or a step did not lead closer.
    /// - [`Error::RetuneNeedsModeCheck`]: Band B is in DV, and the way touches
    ///   223.000 to 223.060 MHz, where the radio can load a saved FM mode. Use
    ///   [`direct_tune_223`](Self::direct_tune_223).
    /// - The [errors of a CAT command](Self#errors-of-a-cat-command).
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

    /// Returns the frequency of a band that is in VFO mode.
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

    /// Goes to `target` step by step, and reads the frequency after each step.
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

    /// Switches a band to a memory channel.
    ///
    /// This reads the channel (`ME`), switches the band to memory mode if needed
    /// (`VM`), and selects the channel (`MR`). If the last command fails, the band
    /// stays in memory mode.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyMemoryChannel`] if the frequency of the channel is 0
    /// Hz, and the [errors of a CAT command](Self#errors-of-a-cat-command).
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

    /// Returns the first memory channel with this name, or `None`.
    ///
    /// Capital and small letters are different. An empty name finds nothing, and
    /// then nothing is read.
    ///
    /// This does not tune; pass the channel to
    /// [`tune_channel`](Self::tune_channel). It reads all names in
    /// [programming mode](super::programming#programming-mode): the radio restarts
    /// its USB connection, and CAT works again when this returns.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn find_channel_by_name(
        &mut self,
        name: &ChannelDisplayName,
    ) -> Result<Option<RegularChannel>, Error> {
        if name.is_empty() {
            return Ok(None);
        }
        let names = self.read_channel_names().await?;
        let found = RegularChannel::all()
            .zip(&names)
            .find(|(_, stored)| *stored == name);
        Ok(found.map(|(channel, _)| channel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::programming::tests::expect_channel_names;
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

    #[tokio::test(start_paused = true)]
    async fn a_channel_is_found_by_its_name() -> TestResult {
        for (name, expected) in [
            ("W1AW/R", Some(1)),
            ("w1aw/r", None),
            ("W1AW", None),
            ("CALLING", Some(3)),
        ] {
            let mut mock = MockTransport::new();
            expect_channel_names(&mut mock, &["", "W1AW/R", "W1AW/R", "CALLING"])?;
            let mut radio = Radio::new(mock);
            let found = radio
                .find_channel_by_name(&ChannelDisplayName::new(name)?)
                .await?;
            assert_eq!(found.map(RegularChannel::as_raw), expected, "{name}");
            radio.transport.assert_complete();
        }

        // Most channels have no name, so an empty one would find the first of them.
        let mut radio = Radio::new(MockTransport::new());
        let found = radio
            .find_channel_by_name(&ChannelDisplayName::new("")?)
            .await?;
        assert_eq!(found, None, "an empty name");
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
