//! Tuning, steps and recalled channels, from every state that a band can be in.

use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
use kenwood_tmd750::memory::vfo::{VfoBand, VfoMemory};
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::types::{
    Band, BandControl, CatChannelRecord, ChannelTone, ChannelTransmit, CurrentMemorySelector,
    DcsCode, Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode, Profile,
    SelectableMode, StepCount, StepDirection, StepSize, Stepped, ToneCode, Tuning, TuningMode,
    WeatherChannel,
};
use kenwood_tmd750::{Error, ProtocolError, Radio, Response, Setting};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use crate::channels::{ON_EVERY_STEP, plain};
use crate::lists::repeater;
use crate::support::{
    Failure, Findings, TestResult, change_settings, connect, new_radio, read_memory, switch_on,
    write_memory,
};

const BANDS: [Band; 2] = [Band::A, Band::B];

fn fm(hz: u32) -> Result<Tuning, Failure> {
    Ok(Tuning::new(Frequency::new(hz)?, SelectableMode::Fm))
}

/// A radio whose DR mode has repeaters on these frequencies, in this order.
async fn with_repeaters(frequencies: &[u32]) -> Result<EmulatedRadio, Failure> {
    let mut records = Vec::new();
    for (index, hz) in frequencies.iter().enumerate() {
        let (name, callsign) = (format!("Repeater {index}"), format!("W{index}AW   C"));
        records.push(repeater(&name, &callsign, *hz)?);
    }
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut memory = before.clone();
    RepeaterList::from_records(RepeaterListKind::Repeater, records)?.store(&mut memory)?;
    let _memory = write_memory(&emulated, &before.replacements(&memory)?).await?;
    Ok(emulated)
}

/// Tune a band, and check everything that the radio reports afterwards.
async fn check_tune(
    radio: &mut Radio<Connection>,
    band: Band,
    tuning: Tuning,
    before: &str,
    findings: &mut Findings,
) {
    let what = format!("band {band}, {before}, to {}", tuning.frequency);
    let Some(tuned) = findings.value(&what, radio.tune(band, &tuning).await) else {
        return;
    };
    let mut wanted = tuned.clone();
    wanted.receive_frequency = tuning.frequency;
    wanted.mode = tuning.mode.into();
    wanted.reverse = false;
    wanted.set_transmit(tuning.transmit);
    wanted.set_tone(tuning.tone);
    findings.holds(tuned == wanted, format!("{what}: {tuned}"));
    findings.equal(&what, radio.get_channel_record(band).await, &wanted);
    findings.equal(&what, radio.get_frequency(band).await, &tuning.frequency);
    findings.equal(&what, radio.get_tuning_mode(band).await, &TuningMode::Vfo);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_is_tuned_from_every_state() -> TestResult {
    let emulated = with_repeaters(&[145_250_000]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    let minus = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
    let plus = ChannelTransmit::Plus(OffsetFrequency::new(5_000_000)?);
    let targets = [
        fm(146_520_000)?,
        fm(146_940_000)?
            .transmit(minus)
            .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?)),
        Tuning::new(Frequency::new(118_008_330)?, SelectableMode::Am),
        Tuning::new(Frequency::new(446_006_250)?, SelectableMode::Nfm),
        Tuning::new(Frequency::new(433_920_000)?, SelectableMode::Dv).transmit(plus),
    ];
    for band in BANDS {
        for target in targets {
            for mode in [
                TuningMode::Memory,
                TuningMode::Call,
                TuningMode::DStarRepeater,
            ] {
                // The air band has no CALL channel.
                let _record = radio.tune(band, &fm(146_000_000)?).await?;
                radio.set_tuning_mode(band, mode).await?;
                let before = format!("{mode} mode");
                check_tune(&mut radio, band, target, &before, &mut findings).await;
            }
            for hz in ON_EVERY_STEP {
                for step in [StepSize::Hz5000, StepSize::Hz30000, StepSize::Hz100000] {
                    radio.set_frequency(band, Frequency::new(hz)?).await?;
                    radio.set_step_size(band, step).await?;
                    let before = format!("{hz} Hz with {step}");
                    check_tune(&mut radio, band, target, &before, &mut findings).await;
                }
            }
        }
    }
    findings.conclude()
}

/// A band keeps the step that it has in the range when it leads to the frequency.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_tuned_band_keeps_a_step_that_fits() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for band in BANDS {
        for (before, tuning, after) in [
            (StepSize::Hz25000, fm(146_525_000)?, StepSize::Hz25000),
            (StepSize::Hz25000, fm(146_520_000)?, StepSize::Hz5000),
            (StepSize::Hz5000, fm(146_512_500)?, StepSize::Hz12500),
            (StepSize::Hz12500, fm(146_506_250)?, StepSize::Hz6250),
            (StepSize::Hz5000, fm(146_502_500)?, StepSize::Hz2500),
            (StepSize::Hz5000, fm(146_501_000)?, StepSize::Hz1000),
            (
                StepSize::Hz5000,
                fm(146_520_000)?.step(StepSize::Hz30000),
                StepSize::Hz30000,
            ),
        ] {
            let start = fm(146_000_000)?.step(before);
            let _record = radio.tune(band, &start).await?;
            let _record = radio.tune(band, &fm(440_000_000)?).await?;
            let what = format!("band {band}, {before}, {}", tuning.frequency);
            let tuned = radio.tune(band, &tuning).await;
            findings.equal(&what, tuned.map(|record| record.receive_step), &after);
            findings.equal(&what, radio.get_step_size(band).await, &after);
        }
    }
    findings.conclude()
}

/// Every kind of [`ChannelTone`].
fn tones() -> Result<[ChannelTone; 8], Failure> {
    let (first, second) = (ToneCode::new(12)?, ToneCode::new(20)?);
    let code = DcsCode::from_code_str("754")?;
    Ok([
        ChannelTone::Tone(first),
        ChannelTone::Ctcss(second),
        ChannelTone::Dcs(code),
        ChannelTone::DcsOff(code),
        ChannelTone::ToneDcs(first, code),
        ChannelTone::DcsCtcss(code, second),
        ChannelTone::ToneCtcss(first, second),
        ChannelTone::Off,
    ])
}

/// Each of them changes its part of the record, and nothing else.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn offset_tone_and_reverse_are_set_in_vfo_mode() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let offsets = [
        ChannelTransmit::Minus(OffsetFrequency::new(600_000)?),
        ChannelTransmit::Plus(OffsetFrequency::new(5_000_000)?),
        ChannelTransmit::Simplex,
    ];
    for band in BANDS {
        let mut wanted = radio.tune(band, &fm(146_940_000)?).await?;
        for reverse in [true, false] {
            wanted.reverse = reverse;
            let what = format!("band {band}, reverse {reverse}");
            findings.equal(what, radio.set_reverse(band, reverse).await, &wanted);
            for transmit in offsets {
                wanted.set_transmit(transmit);
                let what = format!("band {band}, {transmit:?}");
                findings.equal(what, radio.set_transmit(band, transmit).await, &wanted);
                for tone in tones()? {
                    wanted.set_tone(tone);
                    let what = format!("band {band}, {tone:?}");
                    findings.equal(&what, radio.set_tone(band, tone).await, &wanted);
                    findings.equal(&what, radio.get_channel_record(band).await, &wanted);
                }
            }
        }
        for mode in [TuningMode::Memory, TuningMode::Call] {
            radio.set_tuning_mode(band, mode).await?;
            let simplex = ChannelTransmit::Simplex;
            for refused in [
                radio.set_transmit(band, simplex).await,
                radio.set_tone(band, ChannelTone::Off).await,
                radio.set_reverse(band, true).await,
            ] {
                let is_refused = matches!(
                    refused,
                    Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
                );
                findings.holds(is_refused, format!("{mode} mode: {refused:?}"));
            }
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

/// Make a band the control band, and go some steps with it.
async fn step(
    radio: &mut Radio<Connection>,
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
fn on(hz: u32) -> Result<Stepped, Failure> {
    Ok(Stepped {
        frequency: Frequency::new(hz)?,
        channel: None,
    })
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn steps_in_vfo_and_call_mode_count_and_go_round() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let (up, down) = (StepDirection::Up, StepDirection::Down);
    for (band, other) in [(Band::A, Band::B), (Band::B, Band::A)] {
        for (from, direction, count, to) in [
            (146_520_000, up, 1, 146_525_000),
            (146_520_000, up, 5, 146_545_000),
            (146_520_000, down, 100, 146_020_000),
            (173_990_000, up, 5, 136_015_000),
            (136_000_000, down, 1, 173_995_000),
        ] {
            let _record = radio.tune(band, &fm(from)?).await?;
            let what = format!("{count} {direction} from {from} on band {band}");
            let stepped = step(&mut radio, band, direction, count).await;
            findings.equal(&what, stepped, &on(to)?);
        }
        radio.set_tuning_mode(band, TuningMode::Call).await?;
        let called = radio.get_frequency(band).await?.as_hz();
        let stepped = step(&mut radio, band, up, 5).await;
        findings.equal("in CALL mode", stepped, &on(called + 25_000)?);
        let mode = radio.get_tuning_mode(band).await;
        findings.equal("after CALL mode", mode, &TuningMode::Vfo);

        let refused = radio.step(other, up, StepCount::ONE).await;
        findings.holds(
            matches!(refused, Err(Error::NotControlBand { .. })),
            format!("the other band: {refused:?}"),
        );
    }
    findings.conclude()
}

/// Band B has a step and a mode for each segment of its frequencies. One begins at
/// 148 MHz. Band A has one step and one mode there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn steps_go_on_with_the_step_of_the_next_segment() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let above = Tuning::new(Frequency::new(150_000_000)?, SelectableMode::Am);
    let below = fm(147_900_000)?.step(StepSize::Hz50000);
    for (band, to, step_size, mode) in [
        (Band::A, 148_150_000, StepSize::Hz50000, OperatingMode::Fm),
        (Band::B, 148_030_000, StepSize::Hz10000, OperatingMode::Am),
    ] {
        let _record = radio.tune(band, &above.step(StepSize::Hz10000)).await?;
        let _record = radio.tune(band, &below).await?;
        let what = format!("five steps from 147.9 MHz on band {band}");
        let stepped = step(&mut radio, band, StepDirection::Up, 5).await;
        findings.equal(&what, stepped, &on(to)?);
        findings.equal(&what, radio.get_step_size(band).await, &step_size);
        findings.equal(&what, radio.get_operating_mode(band).await, &mode);
    }
    findings.conclude()
}

/// On band B, narrow FM stays only when it was set together with the frequency.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn narrow_fm_stays_on_band_b_when_it_was_tuned() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let next = Frequency::new(146_540_000)?;
    let narrow = Tuning::new(Frequency::new(146_520_000)?, SelectableMode::Nfm);
    for (band, after_the_command) in [(Band::A, OperatingMode::Nfm), (Band::B, OperatingMode::Fm)] {
        let _record = radio.tune(band, &fm(146_520_000)?).await?;
        radio.set_operating_mode(band, SelectableMode::Nfm).await?;
        radio.set_frequency(band, next).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, the mode, then a frequency");
        findings.equal(what, mode, &after_the_command);

        radio.set_operating_mode(band, SelectableMode::Nfm).await?;
        let _position = step(&mut radio, band, StepDirection::Up, 1).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, the mode, then a step");
        findings.equal(what, mode, &after_the_command);

        let _record = radio.tune(band, &narrow).await?;
        radio.set_frequency(band, next).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, tuned, then a frequency");
        findings.equal(what, mode, &OperatingMode::Nfm);

        let _position = step(&mut radio, band, StepDirection::Up, 1).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, tuned, then a step");
        findings.equal(what, mode, &OperatingMode::Nfm);
    }
    findings.conclude()
}

/// Two channels can have one frequency, as repeaters with different tones do.
/// The APRS channel and the weather channels come after them.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn steps_in_memory_mode_go_from_channel_to_channel() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let (first, second) = (
        MemoryChannelAddress::regular(21)?,
        MemoryChannelAddress::regular(40)?,
    );
    for channel in [first, second] {
        let _kept = radio
            .write_memory_channel(channel, fm(145_000_000)?)
            .await?;
    }
    let (up, down) = (StepDirection::Up, StepDirection::Down);
    let (first, second) = (
        CurrentMemorySelector::Address(first),
        CurrentMemorySelector::Address(second),
    );
    let third_weather = CurrentMemorySelector::Weather(WeatherChannel::new(3)?);
    for band in BANDS {
        radio
            .recall_channel(band, MemoryChannelAddress::regular(21)?)
            .await?;
        for (direction, count, channel, hz) in [
            (up, 1, second, 145_000_000),
            (up, 1, CurrentMemorySelector::Aprs, 144_390_000),
            (down, 2, first, 145_000_000),
            (up, 5, third_weather, 162_475_000),
            (up, 9, second, 145_000_000),
        ] {
            let what = format!("{count} {direction} to {channel} on band {band}");
            let expected = Stepped {
                frequency: Frequency::new(hz)?,
                channel: Some(channel),
            };
            let stepped = step(&mut radio, band, direction, count).await;
            findings.equal(&what, stepped, &expected);
            let current = radio.get_current_channel(band).await;
            findings.equal(&what, current, &Some(channel));
        }
    }
    findings.conclude()
}

/// The first two repeaters have one frequency.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn steps_in_dr_mode_go_from_repeater_to_repeater() -> TestResult {
    let repeaters = [145_100_000, 145_100_000, 145_300_000, 444_500_000];
    let emulated = with_repeaters(&repeaters).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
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
            let hz = repeaters.get(repeater).ok_or("no such repeater")?;
            let stepped = step(&mut radio, band, direction, count).await;
            findings.equal(what, stepped, &on(*hz)?);
        }
        let mode = radio.get_operating_mode(band).await;
        findings.equal("the mode", mode, &OperatingMode::Dr);
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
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

/// Where `FQ` tunes a band, or `None` when the radio refuses it.
async fn tuned_to(
    radio: &mut Radio<Connection>,
    band: Band,
    hz: u32,
) -> Result<Option<Frequency>, Failure> {
    let line = CatLine::new(&format!("FQ {},{hz:010}", u8::from(band)))?;
    match radio.send_cat_line(&line).await? {
        Response::Frequency { frequency, .. } => Ok(Some(frequency)),
        Response::NotAvailable => Ok(None),
        reply => Err(format!("{line}: {reply:?}").into()),
    }
}

/// The next four multiples of a step, and the frequencies around each of them
/// where one step ends and the next begins.
fn around_multiples(first: u32, step: StepSize) -> Result<Vec<u32>, Failure> {
    let mut frequencies = Vec::new();
    for count in 1..=4 {
        let multiple = Frequency::new(first + count * step.as_hz())?.rounded_to(step);
        let hz = multiple.as_hz();
        frequencies.extend([751, 750, 671, 670, 1, 0].map(|below| hz - below));
        frequencies.push(hz + 1);
    }
    Ok(frequencies)
}

/// `Frequency::rounded_to` tells where the radio tunes, with every step.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_frequency_is_rounded_as_the_radio_does() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for (band, first) in [Band::A, Band::B, Band::A, Band::B]
        .into_iter()
        .zip(ON_EVERY_STEP)
    {
        for step in StepSize::ALL {
            // The step of 8.33 kHz is for the air band.
            if step == StepSize::Hz8330 && first > 136_000_000 {
                continue;
            }
            radio.set_frequency(band, Frequency::new(first)?).await?;
            radio.set_step_size(band, step).await?;
            for hz in around_multiples(first, step)? {
                let expected = Frequency::new(hz)?.rounded_to(step);
                let tuned = tuned_to(&mut radio, band, hz).await?;
                findings.holds(
                    tuned == Some(expected),
                    format!("{hz} with {step}: {tuned:?} instead of {expected}"),
                );
            }
        }
    }
    findings.conclude()
}

/// The channels between 118.0 and 118.1 MHz, by both commands and by steps.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_raster_of_the_air_band_is_exact() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let am = |hz| Frequency::new(hz).map(|frequency| Tuning::new(frequency, SelectableMode::Am));
    let mut raster = Vec::new();
    for hz in (118_000_000..118_100_000).step_by(25_000) {
        raster.extend([hz, hz + 8_330, hz + 16_670]);
    }
    for band in BANDS {
        for hz in &raster {
            let tuning = am(*hz)?.step(StepSize::Hz8330);
            check_tune(&mut radio, band, tuning, "8.33 kHz", &mut findings).await;
        }
        for hz in raster.iter().rev() {
            let result = radio.set_frequency(band, Frequency::new(*hz)?).await;
            let _done = findings.value(hz, result);
        }
        for hz in raster.iter().skip(1) {
            let stepped = step(&mut radio, band, StepDirection::Up, 1).await;
            findings.equal("the next channel", stepped, &on(*hz)?);
        }
    }
    findings.conclude()
}

/// From the last 750 Hz below it the radio goes up to 524 MHz, where no band
/// receives. The library reads the band there and tunes it away.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_b_can_be_at_524_mhz() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    for step in [StepSize::Hz6250, StepSize::Hz12500] {
        for hz in [523_999_249, 523_999_250, 523_999_999] {
            let _record = radio.tune(Band::B, &fm(520_000_000)?.step(step)).await?;
            let entered = Frequency::new(hz)?;
            let what = format!("{hz} Hz with {step}");
            let adjusted = radio.set_frequency(Band::B, entered).await;
            findings.holds(
                matches!(adjusted, Err(Error::FrequencyAdjusted { .. })),
                format!("{what}: {adjusted:?}"),
            );
            let tuned = radio.get_frequency(Band::B).await;
            findings.equal(&what, tuned, &entered.rounded_to(step));
        }
        let away = fm(146_520_000)?;
        check_tune(&mut radio, Band::B, away, "at 524 MHz", &mut findings).await;
    }
    findings.conclude()
}

/// What the library refuses by itself, the radio refuses too: frequencies that a
/// band does not receive, and a step of 8.33 kHz above the air band. Every range
/// ends at an even number of megahertz.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_receives_what_the_library_says() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    let mut records = Vec::new();
    for hz in (108_000_000..524_000_000).step_by(2_000_000) {
        records.extend([plain(hz)?, plain(hz + 1_995_000)?]);
    }
    records.push(plain(Frequency::MAX_HZ)?);
    for hz in [135_975_000, 136_000_000] {
        records.push(CatChannelRecord {
            receive_step: StepSize::Hz8330,
            ..plain(hz)?
        });
    }
    for band in BANDS {
        for record in &records {
            let fields = record.to_wire_fields();
            let line = CatLine::new(&format!("FO {},{fields}", u8::from(band)))?;
            let reply = radio.send_cat_line(&line).await?;
            let is_refused = matches!(reply, Response::NotAvailable);
            let result = radio.set_channel_record(band, record).await;
            let is_own_refusal = matches!(
                result,
                Err(Error::NotReceived { .. } | Error::StepDoesNotFit { .. })
            );
            findings.holds(
                is_refused == is_own_refusal && is_refused == result.is_err(),
                format!("{line}: {reply:?}, {result:?}"),
            );
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_is_recalled_from_every_tuning_mode() -> TestResult {
    let emulated = with_repeaters(&[145_250_000]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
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

/// In CALL mode the radio can name the channel from before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_has_a_channel_only_in_memory_mode() -> TestResult {
    let emulated = with_repeaters(&[145_250_000]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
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
    findings.conclude()
}
