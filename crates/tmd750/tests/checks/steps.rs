//! Steps up and down, and recalled channels, in every tuning mode.

use std::iter;

use kenwood_tmd750::types::{
    Band, BandControl, BandDisplay, CurrentMemorySelector, Frequency, MemoryChannelAddress,
    OperatingMode, SelectableMode, StepCount, StepDirection, StepSize, Stepped, Tuning, TuningMode,
    WeatherChannel,
};
use kenwood_tmd750::{Error, Radio};
use kenwood_transport::Transport;

use super::commands::BANDS;
use super::tuning::fm;
use super::{Failure, Findings, TestResult};

/// Make a band the control band, and go some steps with it.
pub(crate) async fn step<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    direction: StepDirection,
    count: u8,
) -> Result<Stepped, Failure> {
    let roles = BandControl {
        control: band,
        ptt: band,
    };
    radio.set_band_control(roles).await?;
    Ok(radio.step(band, direction, StepCount::new(count)?).await?)
}

/// Where a band is outside Memory mode.
pub(crate) fn on(hz: u32) -> Result<Stepped, Failure> {
    Ok(Stepped {
        frequency: Frequency::new(hz)?,
        channel: None,
    })
}

/// In VFO and CALL mode. The CALL channel of 146 MHz has a step of 5 kHz.
pub(crate) async fn steps_count_and_go_round<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let (up, down) = (StepDirection::Up, StepDirection::Down);
    for (band, other) in [(Band::A, Band::B), (Band::B, Band::A)] {
        // Band B goes on with the step that it has at the other end.
        for end in [136_000_000, 173_995_000] {
            let end = fm(end)?.step(StepSize::Hz5000);
            let _record = radio.tune(band, &end).await?;
        }
        for (from, direction, count, to) in [
            (146_520_000, up, 1, 146_525_000),
            (146_520_000, up, 5, 146_545_000),
            (146_520_000, down, 100, 146_020_000),
            (173_990_000, up, 5, 136_015_000),
            (136_000_000, down, 1, 173_995_000),
        ] {
            let start = fm(from)?.step(StepSize::Hz5000);
            let _record = radio.tune(band, &start).await?;
            let what = format!("{count} {direction} from {from} on band {band}");
            let stepped = step(radio, band, direction, count).await;
            findings.equal(&what, stepped, &on(to)?);
        }
        let start = fm(440_000_000)?.step(StepSize::Hz25000);
        let _record = radio.tune(band, &start).await?;
        let stepped = step(radio, band, up, 100).await;
        findings.equal("100 steps of 25 kHz", stepped, &on(442_500_000)?);

        let start = fm(146_000_000)?.step(StepSize::Hz25000);
        let _record = radio.tune(band, &start).await?;
        radio.set_tuning_mode(band, TuningMode::Call).await?;
        let step_size = radio.get_step_size(band).await;
        findings.equal("in CALL mode", step_size, &StepSize::Hz5000);
        let called = radio.get_frequency(band).await?.as_hz();
        let stepped = step(radio, band, up, 5).await;
        findings.equal("in CALL mode", stepped, &on(called + 25_000)?);
        let mode = radio.get_tuning_mode(band).await;
        findings.equal("after CALL mode", mode, &TuningMode::Vfo);

        let refused = radio.step(other, up, StepCount::ONE).await;
        findings.holds(
            matches!(refused, Err(Error::NotControlBand { .. })),
            format!("the other band: {refused:?}"),
        );
    }
    Ok(())
}

/// Band B has a step and a mode for each segment of its frequencies. One begins
/// at 148 MHz. Band A has one step and one mode there.
pub(crate) async fn steps_go_on_in_the_next_segment<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let above = Tuning::new(Frequency::new(150_000_000)?, SelectableMode::Am);
    let below = fm(147_900_000)?.step(StepSize::Hz50000);
    for (band, to, step_size, mode) in [
        (Band::A, 148_150_000, StepSize::Hz50000, OperatingMode::Fm),
        (Band::B, 148_030_000, StepSize::Hz10000, OperatingMode::Am),
    ] {
        let _record = radio.tune(band, &above.step(StepSize::Hz10000)).await?;
        let _record = radio.tune(band, &below).await?;
        let what = format!("five steps from 147.9 MHz on band {band}");
        let stepped = step(radio, band, StepDirection::Up, 5).await;
        findings.equal(&what, stepped, &on(to)?);
        findings.equal(&what, radio.get_step_size(band).await, &step_size);
        findings.equal(&what, radio.get_operating_mode(band).await, &mode);
    }
    Ok(())
}

/// The frequency of the priority channel, if a radio has one. No command reads
/// it.
pub(crate) const PRIORITY: u32 = 146_520_000;

/// The stored channels in the order in which the radio steps through them. Of
/// the regular ones there are only `regular`.
async fn channels_in_order<T: Transport>(
    radio: &mut Radio<T>,
    regular: [MemoryChannelAddress; 2],
    priority: Option<u32>,
) -> Result<Vec<Stepped>, Failure> {
    let mut addresses = regular.to_vec();
    for index in 0..50 {
        addresses.push(MemoryChannelAddress::program_scan_lower(index)?);
        addresses.push(MemoryChannelAddress::program_scan_upper(index)?);
    }
    let mut channels = Vec::new();
    for address in addresses {
        if let Some(record) = radio.get_memory_channel(address).await? {
            channels.push(Stepped {
                frequency: record.channel.receive_frequency,
                channel: Some(CurrentMemorySelector::Address(address)),
            });
        }
    }
    if let Some(hz) = priority {
        channels.push(Stepped {
            frequency: Frequency::new(hz)?,
            channel: Some(CurrentMemorySelector::Address(
                MemoryChannelAddress::Priority,
            )),
        });
    }
    // No command reads the APRS channel either.
    channels.push(Stepped {
        frequency: Frequency::new(144_390_000)?,
        channel: Some(CurrentMemorySelector::Aprs),
    });
    for channel in WeatherChannel::all() {
        let record = radio.get_memory_channel(channel).await?;
        let record = record.ok_or("a weather channel is empty")?;
        channels.push(Stepped {
            frequency: record.channel.receive_frequency,
            channel: Some(CurrentMemorySelector::Weather(channel)),
        });
    }
    Ok(channels)
}

/// Through all stored channels to the first one again, and many at once. Two
/// have one frequency, as repeaters with different tones do. The radio has no
/// regular channel before. `priority` is the frequency of its priority channel.
pub(crate) async fn steps_in_memory_mode_go_from_channel_to_channel<T: Transport>(
    radio: &mut Radio<T>,
    priority: Option<u32>,
    findings: &mut Findings,
) -> TestResult {
    let regular = [
        MemoryChannelAddress::regular(21)?,
        MemoryChannelAddress::regular(40)?,
    ];
    for channel in regular {
        let _kept = radio
            .write_memory_channel(channel, fm(145_000_000)?)
            .await?;
    }
    let channels = channels_in_order(radio, regular, priority).await?;
    let (up, down) = (StepDirection::Up, StepDirection::Down);
    let round = iter::repeat_n((up, 1), channels.len());
    for band in BANDS {
        radio
            .recall_channel(band, MemoryChannelAddress::regular(21)?)
            .await?;
        let mut at = 0;
        for (direction, count) in round.clone().chain([(down, 2), (up, 5), (down, 100)]) {
            at += match direction {
                StepDirection::Up => count,
                StepDirection::Down => 100 * channels.len() - count,
            };
            at %= channels.len();
            let expected = channels.get(at).ok_or("no such channel")?;
            let what = format!("{count} {direction} to {expected} on band {band}");
            let stepped = step(radio, band, direction, u8::try_from(count)?).await;
            findings.equal(&what, stepped, expected);
            let current = radio.get_current_channel(band).await;
            findings.equal(&what, current, &expected.channel);
        }
        // Only a step leads to the priority channel, also when there is one.
        let before = radio.get_current_channel(band).await?;
        let refused = radio
            .recall_channel(band, MemoryChannelAddress::Priority)
            .await;
        findings.refused(format!("the priority channel on band {band}"), refused);
        let current = radio.get_current_channel(band).await;
        findings.equal("after the priority channel", current, &before);
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
    }
    Ok(())
}

/// The frequencies of the repeaters that DR mode has to have for
/// [`steps_in_dr_mode_go_from_repeater_to_repeater`]. The first two are the
/// same.
pub(crate) const REPEATERS: [u32; 4] = [145_100_000, 145_100_000, 145_300_000, 444_500_000];

/// The radio has the [`REPEATERS`], and both bands have the first of them
/// selected, as in a new radio.
pub(crate) async fn steps_in_dr_mode_go_from_repeater_to_repeater<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let (up, down) = (StepDirection::Up, StepDirection::Down);
    for band in BANDS {
        radio
            .set_tuning_mode(band, TuningMode::DStarRepeater)
            .await?;
        for (direction, count, repeater) in [
            (up, 1, 1),
            (up, 1, 2),
            (up, 3, 1),
            (down, 1, 0),
            (down, 1, 3),
            (up, 100, 3),
            (up, 3, 2),
        ] {
            let what = format!("{count} {direction} to repeater {repeater} on band {band}");
            let hz = REPEATERS.get(repeater).ok_or("no such repeater")?;
            let stepped = step(radio, band, direction, count).await;
            findings.equal(what, stepped, &on(*hz)?);
        }
        let mode = radio.get_operating_mode(band).await;
        findings.equal("the mode", mode, &OperatingMode::Dr);
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
    }
    Ok(())
}

/// A stored channel is recalled. One that is empty, that the band does not
/// receive, or that the radio refuses leaves the band as it was. The radio has
/// a repeater for DR mode, and channel 500 is empty.
pub(crate) async fn a_channel_is_recalled_from_every_tuning_mode<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let wanted = MemoryChannelAddress::regular(21)?;
    let only_on_b = MemoryChannelAddress::regular(300)?;
    let empty = MemoryChannelAddress::regular(500)?;
    let _kept = radio.write_memory_channel(wanted, fm(146_520_000)?).await?;
    let _kept = radio
        .write_memory_channel(only_on_b, fm(300_000_000)?)
        .await?;
    for band in BANDS {
        for mode in [
            TuningMode::Vfo,
            TuningMode::Memory,
            TuningMode::Call,
            TuningMode::DStarRepeater,
        ] {
            let what = format!("band {band} in {mode} mode");
            let _record = radio.tune(band, &fm(440_000_000)?).await?;
            radio.set_tuning_mode(band, mode).await?;
            let before = radio.get_frequency(band).await?;
            let refused = radio.recall_channel(band, empty).await;
            findings.holds(
                matches!(refused, Err(Error::ChannelEmpty { .. })),
                format!("{what}: {refused:?}"),
            );
            if band == Band::A {
                let refused = radio.recall_channel(band, only_on_b).await;
                findings.holds(
                    matches!(refused, Err(Error::NotReceived { .. })),
                    format!("{what}: {refused:?}"),
                );
            }
            let refused = radio
                .recall_channel(band, MemoryChannelAddress::Priority)
                .await;
            findings.refused(format!("{what}: the priority channel"), refused);
            findings.equal(&what, radio.get_tuning_mode(band).await, &mode);
            findings.equal(&what, radio.get_frequency(band).await, &before);

            let _done = findings.value(&what, radio.recall_channel(band, wanted).await);
            let current = radio.get_current_channel(band).await;
            let expected = Some(CurrentMemorySelector::Address(wanted));
            findings.equal(&what, current, &expected);
            let frequency = Frequency::new(146_520_000)?;
            findings.equal(&what, radio.get_frequency(band).await, &frequency);
        }
    }
    let recalled = radio.recall_channel(Band::B, only_on_b).await;
    let _done = findings.value("300 MHz", recalled);
    Ok(())
}

/// A band follows a change of the channel that it is on, or that it was on
/// before CALL mode. When it cannot, because it is hidden or does not receive
/// the frequency, the channel stays as it was. The radio would answer nothing
/// more otherwise.
pub(crate) async fn a_channel_in_use_changes_only_with_its_band<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let channel = MemoryChannelAddress::regular(21)?;
    let other = MemoryChannelAddress::regular(22)?;
    let first = fm(145_500_000)?;
    let second = fm(146_520_000)?;
    let only_on_b = fm(300_000_000)?;
    for (band, shown) in [(Band::A, Band::B), (Band::B, Band::A)] {
        for mode in [TuningMode::Memory, TuningMode::Call] {
            let what = format!("band {band} in {mode} mode");
            let _tuned = radio.tune(shown, &first).await?;
            let _kept = radio.write_memory_channel(channel, first).await?;
            radio.recall_channel(band, channel).await?;
            radio.set_tuning_mode(band, mode).await?;
            let is_in_use = |changed: &Result<(), Error>| matches!(changed, Err(Error::ChannelInUse { band: on, .. }) if *on == band);

            if band == Band::A {
                let write = radio.write_memory_channel(channel, only_on_b);
                let refused = write.await.map(drop);
                findings.holds(is_in_use(&refused), format!("{what}: {refused:?}"));
            }
            let roles = BandControl {
                control: shown,
                ptt: shown,
            };
            radio.set_band_control(roles).await?;
            radio.set_band_display(BandDisplay::Single).await?;
            let write = radio.write_memory_channel(channel, second);
            let refused = write.await.map(drop);
            findings.holds(is_in_use(&refused), format!("{what}, hidden: {refused:?}"));
            let refused = radio.clear_memory_channel(channel).await;
            findings.holds(is_in_use(&refused), format!("{what}, hidden: {refused:?}"));
            let kept = radio.get_memory_channel(channel).await;
            findings.equal(&what, kept, &Some(first.into()));
            let free = radio.write_memory_channel(other, second).await;
            let _done = findings.value(format!("{what}: another channel"), free);

            radio.set_band_display(BandDisplay::Dual).await?;
            let write = radio.write_memory_channel(channel, second).await;
            let _done = findings.value(&what, write);
            let frequency = radio.get_frequency(band).await;
            findings.equal(&what, frequency, &second.frequency);
            let mode = radio.get_tuning_mode(band).await;
            findings.equal(&what, mode, &TuningMode::Memory);
            let _done = findings.value(&what, radio.clear_memory_channel(channel).await);
            let mode = radio.get_tuning_mode(band).await;
            findings.equal(&what, mode, &TuningMode::Vfo);
        }
    }
    Ok(())
}

/// In CALL mode the radio can name the channel from before. The radio has a
/// repeater for DR mode.
pub(crate) async fn a_band_has_a_channel_only_in_memory_mode<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let weather = WeatherChannel::new(1)?;
    for band in BANDS {
        for before in [TuningMode::Vfo, TuningMode::Memory] {
            for mode in [TuningMode::Vfo, TuningMode::Call, TuningMode::DStarRepeater] {
                let what = format!("band {band} in {mode} mode after {before} mode");
                radio.recall_channel(band, weather).await?;
                let current = radio.get_current_channel(band).await;
                let expected = Some(CurrentMemorySelector::Weather(weather));
                findings.equal(&what, current, &expected);
                radio.set_tuning_mode(band, before).await?;
                radio.set_tuning_mode(band, mode).await?;
                findings.equal(&what, radio.get_current_channel(band).await, &None);
            }
        }
    }
    Ok(())
}
