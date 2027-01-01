//! The commands of normal operation.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::types::SquelchLevel;
use kenwood_tmd750::{Channels, Radio, Setting, TmD750};
use kenwood_transport::Transport;

use crate::checks::commands::BANDS;
use crate::checks::tasks::prepare;
use crate::checks::{Findings, TestResult, commands, random, records, steps, tuning};
use crate::support::{ClockBefore, check_commands, check_tasks, connected};

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_command_works() -> TestResult {
    // The first one needs a radio without regular channels.
    check_commands!(
        "commands",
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
            settings_take_their_values,
            commands::the_packet_mode_changes,
            commands::the_packet_mode_of_a_hidden_band_ends,
            commands::commands_without_a_method_are_answered_as_documented,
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
    )
}

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn stored_channels_are_in_the_memory() -> TestResult {
    check_tasks!("channels", &[], [channels_hold_every_record])
}

/// Store the channels by command, and compare them with what programming mode
/// reads.
async fn channels_hold_every_record(
    tm_d750: &mut TmD750,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    let stored = records::channels_hold_every_record(&mut radio, findings).await?;
    radio.close().await?;
    let memory = tm_d750.read_memory(&Channels::regions()).await?;
    stored.compare(&memory, findings)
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

/// Bluetooth stays on when the commands go over it.
async fn settings_take_their_values<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let is_over_bluetooth = connected()?.endpoint().uses_bluetooth();
    let left_out = is_over_bluetooth.then_some(Setting::Bluetooth);
    commands::settings_take_their_values(radio, left_out, findings).await
}

/// Set the clock several times, and then to the time that it would show without
/// that.
async fn the_clock_goes_on_afterwards<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let clock = ClockBefore::read(radio).await?;
    let outcome = commands::the_clock_is_set_and_goes_on(radio, findings).await;
    clock.put_back(radio).await?;
    outcome
}
