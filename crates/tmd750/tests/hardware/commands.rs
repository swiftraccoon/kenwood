//! The commands of normal operation.

use std::time::Duration;

use kenwood_tmd750::types::{RealTimeClock, SquelchLevel};
use kenwood_tmd750::{Channels, Radio};
use kenwood_transport::Transport;
use tokio::time::Instant;

use crate::checks::commands::BANDS;
use crate::checks::{Failure, Findings, TestResult, commands, random, records, steps, tuning};
use crate::support::{check_commands, connected, on_a_radio_like_new};

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_command_works() -> TestResult {
    if connected()?.endpoint().uses_bluetooth() {
        println!("nothing was tried: this needs a USB port, because it turns Bluetooth off");
        return Ok(());
    }
    on_a_radio_like_new("commands", &[], async |like_new, findings| {
        let mut radio = like_new.tm_d750.connect().await?;
        // The first one needs a radio without regular channels.
        check_commands!(
            radio,
            findings,
            [
                steps_in_memory_mode_go_from_channel_to_channel,
                steps::steps_in_dr_mode_go_from_repeater_to_repeater,
                steps::steps_count_and_go_round,
                steps::steps_go_on_in_the_next_segment,
                steps::a_channel_is_recalled_from_every_tuning_mode,
                steps::a_band_has_a_channel_only_in_memory_mode,
                steps::a_channel_in_use_changes_only_with_its_band,
                commands::each_band_takes_every_value,
                volumes_are_set,
                commands::the_display_brings_back_the_volumes_of_the_knobs,
                commands::the_whole_radio_takes_every_value,
                commands::steps_are_as_large_as_the_step_size,
                commands::settings_take_their_values,
                commands::the_packet_mode_changes,
                commands::the_packet_mode_of_a_hidden_band_ends,
                commands::weather_channels_are_read_and_recalled,
                the_clock_goes_on_afterwards,
                tuning::a_band_is_tuned_from_every_state,
                tuning::a_frequency_is_set_from_every_tuning_mode,
                tuning::a_tuned_band_keeps_a_step_that_fits,
                tuning::offset_tone_and_reverse_are_set_in_vfo_mode,
                tuning::a_channel_is_copied_to_the_vfo,
                tuning::narrow_fm_stays_on_band_b_when_it_was_tuned,
                tuning::a_frequency_is_rounded_as_the_radio_does,
                tuning::the_raster_of_the_air_band_is_exact,
                tuning::band_b_can_be_at_524_mhz,
                tuning::a_band_receives_what_the_library_says,
                random::each_call_changes_what_it_says,
                vfos_take_every_record,
                records::a_record_is_exact_after_every_other_range,
                records::program_scan_channels_are_written,
            ]
        );
        let stored = records::channels_hold_every_record(&mut radio, findings).await?;
        radio.close().await?;
        let memory = like_new.tm_d750.read_memory(&Channels::regions()).await?;
        stored.compare(&memory, findings)
    })
    .await
}

async fn steps_in_memory_mode_go_from_channel_to_channel<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let priority = Some(steps::PRIORITY);
    steps::steps_in_memory_mode_go_from_channel_to_channel(radio, priority, findings).await
}

async fn vfos_take_every_record<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for band in BANDS {
        records::a_vfo_takes_every_record(radio, band, findings).await?;
    }
    Ok(())
}

/// The lowest, the highest and some other volumes, with time after each. The
/// squelch is closed.
async fn volumes_are_set<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for band in BANDS {
        radio.set_squelch(band, SquelchLevel::new(31)?).await?;
    }
    for level in [1, 50, 100, 199, 200, 0] {
        commands::the_volume_is_set(radio, [level], findings).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

/// Set the clock several times, and then to the time that it would show without
/// that.
async fn the_clock_goes_on_afterwards<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let (begin, clock) = next_second(radio).await?;
    let outcome = commands::the_clock_is_set_and_goes_on(radio, findings).await;
    let passed = begin.elapsed().as_secs() + 1;
    let clock = RealTimeClock::from_unix_time(clock.to_unix_time() + i64::try_from(passed)?)?;
    tokio::time::sleep_until(begin + Duration::from_secs(passed)).await;
    radio.set_real_time_clock(clock).await?;
    outcome
}

/// Wait until the clock shows another second.
async fn next_second<T: Transport>(
    radio: &mut Radio<T>,
) -> Result<(Instant, RealTimeClock), Failure> {
    let first = radio.get_real_time_clock().await?;
    loop {
        let clock = radio.get_real_time_clock().await?;
        if clock != first {
            return Ok((Instant::now(), clock));
        }
    }
}
