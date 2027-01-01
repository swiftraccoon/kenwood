//! Tuning a band, from every state that it can be in.

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::types::{
    Band, CatChannelRecord, ChannelTone, ChannelTransmit, DcsCode, Frequency, MemoryChannelAddress,
    OffsetFrequency, OperatingMode, SelectableMode, StepDirection, StepSize, ToneCode, Tuning,
    TuningMode,
};
use kenwood_tmd750::{Error, Radio};
use kenwood_transport::Transport;

use super::commands::BANDS;
use super::records::{ON_EVERY_STEP, plain};
use super::steps::{on, step};
use super::{Failure, Findings, TestResult};

/// This frequency in FM.
pub(crate) fn fm(hz: u32) -> Result<Tuning, Failure> {
    Ok(Tuning::new(Frequency::new(hz)?, SelectableMode::Fm))
}

/// Tune a band, and check everything that the radio reports afterwards.
pub(crate) async fn check_tune<T: Transport>(
    radio: &mut Radio<T>,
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
    wanted.set_transmit(tuning.transmit);
    wanted.set_tone(tuning.tone);
    findings.holds(tuned == wanted, format!("{what}: {tuned}"));
    findings.equal(&what, radio.get_channel_record(band).await, &wanted);
    findings.equal(&what, radio.get_frequency(band).await, &tuning.frequency);
    findings.equal(&what, radio.get_tuning_mode(band).await, &TuningMode::Vfo);
}

/// From every tuning mode, and from every range with other steps. The radio has
/// a repeater for DR mode.
pub(crate) async fn a_band_is_tuned_from_every_state<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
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
                check_tune(radio, band, target, &before, findings).await;
            }
            for hz in ON_EVERY_STEP {
                for step in [StepSize::Hz5000, StepSize::Hz30000, StepSize::Hz100000] {
                    radio.set_frequency(band, Frequency::new(hz)?).await?;
                    radio.set_step_size(band, step).await?;
                    let before = format!("{hz} Hz with {step}");
                    check_tune(radio, band, target, &before, findings).await;
                }
            }
        }
    }
    Ok(())
}

/// From every tuning mode the frequency goes to the VFO, which then takes a
/// step, a tuning step and a mode. The radio has a repeater for DR mode.
pub(crate) async fn a_frequency_is_set_from_every_tuning_mode<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let to = Frequency::new(146_520_000)?;
    for band in BANDS {
        for mode in [
            TuningMode::Vfo,
            TuningMode::Memory,
            TuningMode::Call,
            TuningMode::DStarRepeater,
        ] {
            // This gives 144 MHz a step of 5 kHz and FM.
            let start = fm(146_000_000)?.step(StepSize::Hz5000);
            let _record = radio.tune(band, &start).await?;
            radio.set_tuning_mode(band, mode).await?;
            let what = format!("band {band}, {mode} mode");
            let _done = findings.value(&what, radio.set_frequency(band, to).await);
            findings.equal(&what, radio.get_tuning_mode(band).await, &TuningMode::Vfo);
            findings.equal(&what, radio.get_frequency(band).await, &to);

            let stepped = step(radio, band, StepDirection::Up, 1).await;
            findings.equal(format!("{what}, a step"), stepped, &on(146_525_000)?);
            let size = radio.set_step_size(band, StepSize::Hz12500).await;
            let _done = findings.value(format!("{what}, a tuning step"), size);
            let dv = radio.set_operating_mode(band, SelectableMode::Dv).await;
            let _done = findings.value(format!("{what}, a mode"), dv);
        }
    }
    Ok(())
}

/// A band keeps the step that it has in the range when it leads to the
/// frequency.
pub(crate) async fn a_tuned_band_keeps_a_step_that_fits<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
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
    Ok(())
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

/// Each of them changes its part of the record in VFO mode, and nothing else.
/// In the other modes the radio refuses the record, so they send none.
pub(crate) async fn offset_tone_and_reverse_are_set_in_vfo_mode<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let offsets = [
        ChannelTransmit::Minus(OffsetFrequency::new(600_000)?),
        ChannelTransmit::Plus(OffsetFrequency::new(5_000_000)?),
        ChannelTransmit::Simplex,
    ];
    for band in BANDS {
        // It leads to every frequency here, also with reverse on.
        let start = fm(146_940_000)?.step(StepSize::Hz5000);
        let mut wanted = radio.tune(band, &start).await?;
        for transmit in offsets {
            wanted.set_transmit(transmit);
            let what = format!("band {band}, {transmit:?}");
            findings.equal(what, radio.set_transmit(band, transmit).await, &wanted);
            for reverse in [true, false] {
                wanted.set_reverse(reverse)?;
                let what = format!("band {band}, {transmit:?}, reverse {reverse}");
                findings.equal(what, radio.set_reverse(band, reverse).await, &wanted);
                for tone in tones()? {
                    wanted.set_tone(tone);
                    let what = format!("band {band}, reverse {reverse}, {tone:?}");
                    findings.equal(&what, radio.set_tone(band, tone).await, &wanted);
                    findings.equal(&what, radio.get_channel_record(band).await, &wanted);
                }
            }
        }
        reverse_exchanges_the_frequencies(radio, band, findings).await?;
        for mode in [TuningMode::Memory, TuningMode::Call] {
            radio.set_tuning_mode(band, mode).await?;
            let record = radio.set_channel_record(band, &wanted).await;
            let is_refused = matches!(
                record,
                Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
            );
            findings.holds(is_refused, format!("{mode} mode: {record:?}"));
            let simplex = ChannelTransmit::Simplex;
            for refused in [
                radio.set_transmit(band, simplex).await,
                radio.set_tone(band, ChannelTone::Off).await,
                radio.set_reverse(band, true).await,
            ] {
                let is_refused = matches!(
                    refused,
                    Err(Error::NotInVfoMode { band: named, mode: is }) if named == band && is == mode
                );
                findings.holds(is_refused, format!("{mode} mode: {refused:?}"));
            }
        }
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
    }
    Ok(())
}

/// The frequency that the radio reports is the one that it receives on, so
/// reverse changes it. The record says where it transmits, and nothing here
/// does.
async fn reverse_exchanges_the_frequencies<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    findings: &mut Findings,
) -> TestResult {
    let normal = Frequency::new(145_000_000)?;
    let offset = OffsetFrequency::new(600_000)?;
    let (plus, minus) = (
        ChannelTransmit::Plus(offset),
        ChannelTransmit::Minus(offset),
    );
    for (transmit, other_hz) in [
        (plus, 145_600_000),
        (minus, 144_400_000),
        (ChannelTransmit::Simplex, 145_000_000),
    ] {
        let other = Frequency::new(other_hz)?;
        let tuning = fm(145_000_000)?.transmit(transmit);
        let _tuned = radio.tune(band, &tuning).await?;
        for (reverse, places) in [
            (false, (normal, other)),
            (true, (other, normal)),
            (true, (other, normal)),
            (false, (normal, other)),
        ] {
            let what = format!("band {band}, {transmit:?}, reverse {reverse}");
            let set = radio.set_reverse(band, reverse).await;
            findings.equal(&what, set.and_then(|record| places_of(&record)), &places);
            findings.equal(&what, radio.get_frequency(band).await, &places.0);
        }
    }

    // With reverse on, whoever says where to transmit switches it off.
    let _tuned = radio.tune(band, &fm(145_000_000)?.transmit(plus)).await?;
    let _reversed = radio.set_reverse(band, true).await?;
    let set = radio.set_transmit(band, minus).await;
    let places = (Frequency::new(145_600_000)?, normal);
    let what = format!("band {band}, another offset with reverse on");
    findings.equal(what, set.and_then(|record| places_of(&record)), &places);
    let _reversed = radio.set_reverse(band, true).await?;
    let set = radio.tune(band, &fm(146_940_000)?.transmit(minus)).await;
    let places = (Frequency::new(146_940_000)?, Frequency::new(146_340_000)?);
    let what = format!("band {band}, a repeater with reverse on");
    findings.equal(what, set.and_then(|record| places_of(&record)), &places);

    // A new frequency alone keeps it.
    let _reversed = radio.set_reverse(band, true).await?;
    radio.set_frequency(band, normal).await?;
    let set = radio.get_channel_record(band).await;
    let places = (normal, Frequency::new(145_600_000)?);
    let what = format!("band {band}, another frequency with reverse on");
    findings.equal(what, set.and_then(|record| places_of(&record)), &places);
    let _normal = radio.tune(band, &fm(146_940_000)?).await?;
    Ok(())
}

/// Where a band with this record receives and transmits.
fn places_of(record: &CatChannelRecord) -> Result<(Frequency, Frequency), Error> {
    Ok((record.receive_frequency, record.transmit_frequency()?))
}

/// What `[M>V]` does at the radio: the record of a channel goes to the VFO.
/// Only a channel can transmit on a frequency of its own.
pub(crate) async fn a_channel_is_copied_to_the_vfo<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let channel = MemoryChannelAddress::regular(21)?;
    let minus = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
    let tone = ChannelTone::Tone(ToneCode::new(12)?);
    let split = ChannelTransmit::Split(Frequency::new(446_000_000)?);
    for tuning in [
        fm(146_940_000)?.transmit(minus).tone(tone),
        fm(146_520_000)?.transmit(split),
    ] {
        let _kept = radio.write_memory_channel(channel, tuning).await?;
        for band in BANDS {
            let what = format!("band {band}, {:?}", tuning.transmit);
            let _in_another_range = radio.tune(band, &fm(440_000_000)?).await?;
            radio.recall_channel(band, channel).await?;
            let mut record = radio.get_channel_record(band).await?;
            radio.set_tuning_mode(band, TuningMode::Vfo).await?;
            if tuning.transmit == split {
                let refused = radio.set_channel_record(band, &record).await;
                let is_refused = matches!(refused, Err(Error::SplitNeedsChannel { .. }));
                findings.holds(is_refused, format!("{what}: {refused:?}"));
                record.set_transmit(ChannelTransmit::Simplex);
            }
            let kept = radio.set_channel_record(band, &record).await;
            findings.equal(&what, kept, &record);
            findings.equal(&what, radio.get_frequency(band).await, &tuning.frequency);
            findings.equal(&what, radio.get_tuning_mode(band).await, &TuningMode::Vfo);
        }
    }
    Ok(())
}

/// On band B, narrow FM stays only when it was set together with the frequency.
pub(crate) async fn narrow_fm_stays_on_band_b_when_it_was_tuned<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let next = Frequency::new(146_540_000)?;
    let wide = fm(146_520_000)?.step(StepSize::Hz5000);
    let narrow = Tuning::new(wide.frequency, SelectableMode::Nfm);
    for (band, after_the_command) in [(Band::A, OperatingMode::Nfm), (Band::B, OperatingMode::Fm)] {
        let _record = radio.tune(band, &wide).await?;
        radio.set_operating_mode(band, SelectableMode::Nfm).await?;
        radio.set_frequency(band, next).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, the mode, then a frequency");
        findings.equal(what, mode, &after_the_command);

        radio.set_operating_mode(band, SelectableMode::Nfm).await?;
        let _position = step(radio, band, StepDirection::Up, 1).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, the mode, then a step");
        findings.equal(what, mode, &after_the_command);

        let _record = radio.tune(band, &narrow).await?;
        radio.set_frequency(band, next).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, tuned, then a frequency");
        findings.equal(what, mode, &OperatingMode::Nfm);

        let _position = step(radio, band, StepDirection::Up, 1).await?;
        let mode = radio.get_operating_mode(band).await;
        let what = format!("band {band}, tuned, then a step");
        findings.equal(what, mode, &OperatingMode::Nfm);
    }
    Ok(())
}

/// Where `FQ` tunes a band, or `None` when the radio refuses it.
async fn tuned_to<T: Transport>(
    radio: &mut Radio<T>,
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
pub(crate) async fn a_frequency_is_rounded_as_the_radio_does<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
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
                let tuned = tuned_to(radio, band, hz).await?;
                findings.holds(
                    tuned == Some(expected),
                    format!("{hz} with {step}: {tuned:?} instead of {expected}"),
                );
            }
        }
    }
    Ok(())
}

/// The channels between 118.0 and 118.1 MHz, by both commands and by steps.
pub(crate) async fn the_raster_of_the_air_band_is_exact<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let am = |hz| Frequency::new(hz).map(|frequency| Tuning::new(frequency, SelectableMode::Am));
    let mut raster = Vec::new();
    for hz in (118_000_000..118_100_000).step_by(25_000) {
        raster.extend([hz, hz + 8_330, hz + 16_670]);
    }
    for band in BANDS {
        for hz in &raster {
            let tuning = am(*hz)?.step(StepSize::Hz8330);
            check_tune(radio, band, tuning, "8.33 kHz", findings).await;
        }
        for hz in raster.iter().rev() {
            let result = radio.set_frequency(band, Frequency::new(*hz)?).await;
            let _done = findings.value(hz, result);
        }
        for hz in raster.iter().skip(1) {
            let stepped = step(radio, band, StepDirection::Up, 1).await;
            findings.equal("the next channel", stepped, &on(*hz)?);
        }
    }
    Ok(())
}

/// From the last 750 Hz below it the radio goes up to 524 MHz, where no band
/// receives. The library reads the band there and tunes it away.
pub(crate) async fn band_b_can_be_at_524_mhz<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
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
        check_tune(radio, Band::B, away, "at 524 MHz", findings).await;
    }
    Ok(())
}

/// What the library refuses by itself, the radio refuses too: frequencies that
/// a band does not receive, and a step of 8.33 kHz above the air band. Every
/// range ends at an even number of megahertz.
pub(crate) async fn a_band_receives_what_the_library_says<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    let mut records = Vec::new();
    for hz in (108_000_000..524_000_000).step_by(2_000_000) {
        records.extend([plain(hz)?, plain(hz + 1_995_000)?]);
    }
    records.push(plain(Frequency::MAX_HZ)?);
    for hz in [135_975_000, 136_000_000] {
        let mut record = plain(hz)?;
        record.receive_step = StepSize::Hz8330;
        records.push(record);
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
    Ok(())
}
