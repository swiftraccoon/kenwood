//! Tuning, steps and recalled channels, from every state that a band can be in.

use std::time::Duration;

use kenwood_tmd750::memory::vfo::{VfoBand, VfoMemory};
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::types::{
    Band, BandControl, CatMemoryChannelRecord, ChannelTransmit, CurrentMemorySelector, Frequency,
    MemoryChannelAddress, OffsetFrequency, Profile, StepCount, StepDirection, StepSize, TuningMode,
};
use kenwood_tmd750::{Channels, Error, ProtocolError, Radio, Response, Setting};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};
use tokio::time::sleep;

use crate::checks::commands::BANDS;
use crate::checks::lists::set_repeaters;
use crate::checks::records::plain;
use crate::checks::steps::{self, PRIORITY, REPEATERS, on, step};
use crate::checks::tuning::{self, check_tune, fm};
use crate::lists::write;
use crate::support::{
    Failure, Findings, TestResult, change_settings, connect, new_radio, read_memory, run_on,
    switch_on, write_memory,
};

run_on!(new_radio() => tuning::{
    a_tuned_band_keeps_a_step_that_fits,
    offset_tone_and_reverse_are_set_in_vfo_mode,
    narrow_fm_stays_on_band_b_when_it_was_tuned,
    a_frequency_is_rounded_as_the_radio_does,
    the_raster_of_the_air_band_is_exact,
    band_b_can_be_at_524_mhz,
    a_band_receives_what_the_library_says,
});

run_on!(new_radio() => steps::{
    steps_count_and_go_round,
    steps_go_on_in_the_next_segment,
    a_channel_in_use_changes_only_with_its_band,
});

run_on!(radio_with_repeaters() => tuning::{
    a_band_is_tuned_from_every_state,
    a_frequency_is_set_from_every_tuning_mode,
});

run_on!(radio_with_repeaters() => steps::{
    steps_in_dr_mode_go_from_repeater_to_repeater,
    a_channel_is_recalled_from_every_tuning_mode,
    a_band_has_a_channel_only_in_memory_mode,
});

/// A radio whose DR mode has repeaters on these frequencies, in this order.
pub(crate) async fn with_repeaters(frequencies: &[u32]) -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut memory = before.clone();
    set_repeaters(&mut memory, frequencies)?;
    let _memory = write_memory(&emulated, &before.replacements(&memory)?).await?;
    Ok(emulated)
}

/// A radio at its USB port, whose DR mode has the [`REPEATERS`].
pub(crate) async fn radio_with_repeaters() -> Result<Radio<Connection>, Failure> {
    connect(&with_repeaters(&REPEATERS).await?, Port::PanelUsb).await
}

/// On a new radio, and on one that also has limits of the program scan and a
/// priority channel.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn steps_in_memory_mode_go_from_channel_to_channel() -> TestResult {
    let mut findings = Findings::default();
    let mut radio = new_radio().await?;
    steps::steps_in_memory_mode_go_from_channel_to_channel(&mut radio, None, &mut findings).await?;

    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut channels = Channels::read(&memory)?;
    for (address, hz) in [
        (MemoryChannelAddress::program_scan_lower(0)?, 144_000_000),
        (MemoryChannelAddress::program_scan_upper(0)?, 146_000_000),
        (MemoryChannelAddress::program_scan_upper(49)?, 148_000_000),
        (MemoryChannelAddress::Priority, PRIORITY),
    ] {
        let record = CatMemoryChannelRecord::from_channel(plain(hz)?, false);
        channels.set(address, &record)?;
    }
    let _memory = write(&emulated, &memory, |memory| channels.store(memory)).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let priority = Some(PRIORITY);
    steps::steps_in_memory_mode_go_from_channel_to_channel(&mut radio, priority, &mut findings)
        .await?;
    findings.conclude()
}

/// Someone turns the tuning dial, and the library sees where the control band
/// is then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_dial_tunes_the_control_band() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for (number, hz) in [(21, 145_100_000), (22, 145_200_000), (23, 145_300_000)] {
        let channel = MemoryChannelAddress::regular(number)?;
        let _kept = radio.write_memory_channel(channel, fm(hz)?).await?;
    }
    for band in BANDS {
        let roles = BandControl {
            control: band,
            ptt: band,
        };
        radio.set_band_control(roles).await?;
        let _record = radio.tune(band, &fm(145_000_000)?).await?;
        for (direction, clicks, hz) in [
            (StepDirection::Up, 1, 145_005_000),
            (StepDirection::Up, 3, 145_020_000),
            (StepDirection::Down, 2, 145_010_000),
        ] {
            emulated.turn_dial(direction, StepCount::new(clicks)?)?;
            sleep(Duration::from_millis(100)).await;
            let what = format!("band {band}, {direction} {clicks}");
            let frequency = radio.get_frequency(band).await;
            findings.equal(what, frequency, &Frequency::new(hz)?);
        }
        let first = MemoryChannelAddress::regular(21)?;
        radio.recall_channel(band, first).await?;
        for (direction, number) in [
            (StepDirection::Up, 22),
            (StepDirection::Up, 23),
            (StepDirection::Down, 22),
        ] {
            emulated.turn_dial(direction, StepCount::ONE)?;
            sleep(Duration::from_millis(100)).await;
            let what = format!("band {band}, {direction} to channel {number}");
            let channel = MemoryChannelAddress::regular(number)?;
            let current = radio.get_current_channel(band).await;
            let expected = Some(CurrentMemorySelector::Address(channel));
            findings.equal(what, current, &expected);
        }
    }
    findings.conclude()
}

/// With reverse a band transmits where it receives otherwise. It may not
/// transmit on the other frequency here.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn reverse_exchanges_the_frequencies() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let below = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
    let _record = radio
        .tune(Band::A, &fm(144_100_000)?.transmit(below))
        .await?;
    findings.refused("on 143.5 MHz", radio.transmit(Band::A).await);
    let _record = radio.set_reverse(Band::A, true).await?;
    let _band = findings.value("on 144.1 MHz", radio.transmit(Band::A).await);
    radio.receive().await?;
    findings.conclude()
}

/// The radio takes a transmit frequency of its own in the record of a VFO, but
/// does not use it there. The band receives on 160 MHz here, where the radio
/// does not transmit.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn only_a_channel_transmits_on_a_frequency_of_its_own() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let line = "FO 0,0160000000,0147500000,2,2,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";
    let reply = radio.send_cat_line(&CatLine::new(line)?).await?;
    findings.holds(
        matches!(reply, Response::ChannelRecord { .. }),
        format!("the record of a VFO: {reply:?}"),
    );
    findings.refused("the VFO", radio.transmit(Band::A).await);

    let split = fm(160_000_000)?.transmit(ChannelTransmit::Split(Frequency::new(147_500_000)?));
    let refused = radio.tune(Band::A, &split).await;
    findings.holds(
        matches!(refused, Err(Error::SplitNeedsChannel { .. })),
        format!("the library: {refused:?}"),
    );
    let channel = MemoryChannelAddress::regular(21)?;
    let _kept = radio.write_memory_channel(channel, split).await?;
    radio.recall_channel(Band::A, channel).await?;
    let _band = findings.value("the channel", radio.transmit(Band::A).await);
    radio.receive().await?;
    findings.conclude()
}

/// Another program can store a record that has no meaning: here with a tone and
/// CTCSS at once, and with an offset of 50 MHz.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_record_that_cannot_be_read_is_replaced() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for band in BANDS {
        for fields in [
            "0146940000,0000600000,2,2,0,1,1,0,0,0,2,12,20,050,2,CQCQCQ,0,00",
            "0146940000,0050000000,2,2,0,0,0,0,0,0,1,08,08,000,0,CQCQCQ,0,00",
        ] {
            let line = format!("FO {},{fields}", u8::from(band));
            let _reply = radio.send_cat_line(&CatLine::new(&line)?).await;
            let unreadable = radio.get_channel_record(band).await;
            findings.holds(
                matches!(
                    unreadable,
                    Err(Error::Protocol(ProtocolError::FieldParse { .. }))
                ),
                format!("{line}: {unreadable:?}"),
            );
            check_tune(&mut radio, band, fm(146_520_000)?, &line, &mut findings).await;
        }
    }
    findings.conclude()
}

/// `Radio::tune` goes beyond the limits of a VFO (Menu 100). Steps and
/// `Radio::set_frequency` do not.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_limits_of_a_vfo_hold_its_steps() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut memory = before.clone();
    let mut vfo = VfoMemory::read(&memory, Profile::PmOff)?;
    vfo.set_limits(VfoBand::A144, 144, 145)?;
    vfo.store(&mut memory)?;
    let _memory = write_memory(&emulated, &before.replacements(&memory)?).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();

    let start = fm(144_500_000)?.step(StepSize::Hz100000);
    let _record = radio.tune(Band::A, &start).await?;
    // Between 144.0 and 145.9 MHz, 20 steps lead back to the start.
    for (count, to) in [(20, 144_500_000), (15, 144_000_000), (100, 144_000_000)] {
        let stepped = step(&mut radio, Band::A, StepDirection::Up, count).await;
        findings.equal(format!("{count} up"), stepped, &on(to)?);
    }
    let above = Frequency::new(146_520_000)?;
    let refused = radio.set_frequency(Band::A, above).await;
    findings.holds(
        matches!(refused, Err(Error::FrequencyAdjusted { requested, .. }) if requested == above),
        format!("set to {above}: {refused:?}"),
    );
    let tuning = fm(146_520_000)?;
    check_tune(&mut radio, Band::A, tuning, "narrow limits", &mut findings).await;
    findings.conclude()
}

/// With Menu 202 on Current Band the radio refuses Memory mode in a range
/// without a channel. Here only 144 and 430 MHz have one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_is_recalled_from_a_range_without_channels() -> TestResult {
    let emulated = with_repeaters(&[223_500_000]).await?;
    change_settings(&emulated, [Setting::RecallMethod.to("Current Band")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    let channel = MemoryChannelAddress::regular(21)?;
    let _kept = radio
        .write_memory_channel(channel, fm(440_100_000)?)
        .await?;
    for band in BANDS {
        for mode in [TuningMode::Vfo, TuningMode::Call, TuningMode::DStarRepeater] {
            let what = format!("band {band} in {mode} mode");
            let _record = radio.tune(band, &fm(223_000_000)?).await?;
            radio.set_tuning_mode(band, mode).await?;
            findings.refused(&what, radio.set_tuning_mode(band, TuningMode::Memory).await);
            let _done = findings.value(&what, radio.recall_channel(band, channel).await);
            let current = radio.get_current_channel(band).await;
            let expected = Some(CurrentMemorySelector::Address(channel));
            findings.equal(&what, current, &expected);

            // The channel is the only one in its range.
            let roles = BandControl {
                control: band,
                ptt: band,
            };
            radio.set_band_control(roles).await?;
            let alone = radio.step(band, StepDirection::Up, StepCount::ONE).await;
            findings.holds(
                matches!(alone, Err(Error::StepNotApplied { .. })),
                format!("{what}: {alone:?}"),
            );
        }
    }
    findings.conclude()
}
