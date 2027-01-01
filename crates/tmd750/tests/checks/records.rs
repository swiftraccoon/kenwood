//! VFO records and memory channels, with every field over its whole range.

use std::collections::BTreeMap;

use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::types::{
    Band, CatChannelRecord, CatMemoryChannelRecord, ChannelTransmit, CrossToneField, DcsCode,
    DigitalCode, DigitalSquelch, Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode,
    SelectableMode, ShiftDirection, StepSize, ToneCode, ToneMode, TransmitSetting, Tuning,
    TuningMode, UrCallsign,
};
use kenwood_tmd750::{Channels, Configuration, Radio};
use kenwood_transport::Transport;

use super::commands::BANDS;
use super::{Failure, Findings, TestResult};

/// Frequencies that every step leads to, one in each range that both bands
/// receive. The first is in the air band, the only one for a step of 8.33 kHz.
pub(super) const ON_EVERY_STEP: [u32; 4] = [118_200_000, 145_800_000, 223_200_000, 440_100_000];

/// First and last frequency of each range, on 5 kHz steps.
const RANGES: [[u32; 2]; 8] = [
    [108_000_000, 117_995_000],
    [118_000_000, 135_995_000],
    [136_000_000, 173_995_000],
    [174_000_000, 215_995_000],
    [216_000_000, 259_995_000],
    [260_000_000, 409_995_000],
    [410_000_000, 469_995_000],
    [470_000_000, 523_995_000],
];

/// Destination callsigns of every form.
const DESTINATIONS: [&str; 9] = [
    "", "CQCQCQ", "W1AW", "W1AW   A", "/W1AW  G", " ABC", "ABCDEFGH", "       U", "/W1AW Z",
];

/// A simplex FM record without a tone. It has an offset of 0.6 MHz, which is
/// not in use.
pub(crate) fn plain(hz: u32) -> Result<CatChannelRecord, Failure> {
    let tuning = Tuning::new(Frequency::new(hz)?, SelectableMode::Fm).step(StepSize::Hz5000);
    let mut record = CatChannelRecord::from(tuning);
    set_unused_offset(&mut record, OffsetFrequency::new(600_000)?);
    Ok(record)
}

/// Let `record` be simplex with this offset.
const fn set_unused_offset(record: &mut CatChannelRecord, offset: OffsetFrequency) {
    record.set_transmit(ChannelTransmit::Plus(offset));
    record.set_transmit(ChannelTransmit::Simplex);
}

/// `record` with these three fields as a command has them, also a combination
/// that no method of the library makes, such as a flag for reverse without an
/// exchange.
pub(crate) fn with_fields(
    record: &CatChannelRecord,
    transmit: TransmitSetting,
    shift: ShiftDirection,
    reverse: bool,
) -> Result<CatChannelRecord, Failure> {
    let mut fields = record.wire_fields();
    fields[1] = transmit.to_wire_string();
    fields[9] = u8::from(reverse).to_string();
    fields[10] = shift.as_raw().to_string();
    let line = format!("FO 0,{}", fields.join(","));
    match Response::from_bytes(line.as_bytes())? {
        Response::ChannelRecord { record, .. } => Ok(record),
        other => Err(format!("{line} is {other:?}").into()),
    }
}

/// The plain record with one field after the other over its whole range.
fn variants(hz: u32) -> Result<Vec<CatChannelRecord>, Failure> {
    let plain = plain(hz)?;
    let mut records = vec![plain.clone()];
    let mut add = |change: &dyn Fn(&mut CatChannelRecord)| {
        let mut record = plain.clone();
        change(&mut record);
        records.push(record);
    };
    add_frequency_fields(&plain, &mut add)?;
    add_tone_fields(&mut add)?;
    add_digital_fields(&mut add)?;
    Ok(records)
}

/// Takes a change to the plain record.
type Add<'a> = dyn FnMut(&dyn Fn(&mut CatChannelRecord)) + 'a;

fn add_frequency_fields(plain: &CatChannelRecord, add: &mut Add<'_>) -> TestResult {
    // The menu of the radio has steps of 50 kHz.
    for hz in [
        0, 1, 50_000, 612_345, 1_600_000, 5_000_000, 7_600_000, 29_950_000,
    ] {
        let offset = OffsetFrequency::new(hz)?;
        add(&|record| set_unused_offset(record, offset));
    }
    for step in StepSize::ALL {
        add(&|record| record.receive_step = step);
        add(&|record| record.transmit_step = step);
    }
    for shift in [
        ShiftDirection::Plus,
        ShiftDirection::Minus,
        ShiftDirection::Minus7Point6MHz,
    ] {
        for reverse in [false, true] {
            let shifted = with_fields(plain, plain.transmit(), shift, reverse)?;
            add(&|record| record.clone_from(&shifted));
        }
    }
    Ok(())
}

fn add_tone_fields(add: &mut Add<'_>) -> TestResult {
    for index in 0..=ToneCode::MAX {
        let tone = ToneCode::new(index)?;
        add(&|record| (record.tone_mode, record.tone_code) = (ToneMode::Tone, tone));
        add(&|record| (record.tone_mode, record.ctcss_code) = (ToneMode::Ctcss, tone));
    }
    for index in 0..=DcsCode::MAX {
        let code = DcsCode::new(index)?;
        add(&|record| (record.tone_mode, record.dcs_code) = (ToneMode::Dcs, code));
    }
    for index in 0..16 {
        let cross_tone = CrossToneField::new(index)?;
        add(&|record| {
            (record.tone_mode, record.cross_tone) = (ToneMode::CrossTone, cross_tone);
        });
    }
    Ok(())
}

fn add_digital_fields(add: &mut Add<'_>) -> TestResult {
    let modes = [
        OperatingMode::Fm,
        OperatingMode::Nfm,
        OperatingMode::Am,
        OperatingMode::Dv,
    ];
    let squelches = [
        DigitalSquelch::Off,
        DigitalSquelch::Code,
        DigitalSquelch::Callsign,
    ];
    for mode in modes {
        for squelch in squelches {
            add(&|record| (record.mode, record.digital_squelch) = (mode, squelch));
        }
    }
    for text in DESTINATIONS {
        let destination = UrCallsign::new(text)?;
        add(&|record| {
            record.mode = OperatingMode::Dv;
            record.ur_call = destination.clone();
        });
    }
    for code in 0..100 {
        let code = DigitalCode::new(code)?;
        add(&|record| {
            record.mode = OperatingMode::Dv;
            (record.digital_squelch, record.digital_code) = (DigitalSquelch::Code, code);
        });
    }
    Ok(())
}

/// Whether a VFO takes the record. The 8.33 kHz step is for receiving in the
/// air band, and the shift of 7.6 MHz for a TM-D750E.
fn fits_a_vfo(record: &CatChannelRecord) -> bool {
    let is_air_band = record.receive_frequency.as_hz() < 136_000_000;
    (is_air_band || record.receive_step != StepSize::Hz8330)
        && record.shift() != ShiftDirection::Minus7Point6MHz
        && record.cross_tone.as_raw() <= 3
}

/// Whether a memory channel takes the record.
const fn fits_a_channel(record: &CatChannelRecord) -> bool {
    record.cross_tone.as_raw() <= 8
}

/// A band takes every record of [`variants`], and both ends of each frequency
/// range that it receives. The band starts in VFO mode.
pub(crate) async fn a_vfo_takes_every_record<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    findings: &mut Findings,
) -> TestResult {
    for hz in ON_EVERY_STEP {
        let tuned = radio.set_frequency(band, Frequency::new(hz)?).await;
        let _done = findings.value(format!("tune to {hz}"), tuned);
        for record in variants(hz)? {
            let what = record.to_wire_fields();
            let result = radio.set_channel_record(band, &record).await;
            if fits_a_vfo(&record) {
                let _done = findings.value(what, result);
            } else {
                findings.refused(what, result);
            }
        }
    }
    for hz in RANGES.into_iter().flatten() {
        let record = plain(hz)?;
        let what = format!("{hz} on band {band}");
        let result = radio.set_channel_record(band, &record).await;
        if band.receives(record.receive_frequency) {
            let _done = findings.value(what, result);
        } else {
            findings.refused(what, result);
        }
    }
    Ok(())
}

/// Every step, in each range, after each other range. With 15 and 30 kHz the
/// radio tunes one step too high the first time.
pub(crate) async fn a_record_is_exact_after_every_other_range<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for band in BANDS {
        for before in ON_EVERY_STEP {
            for hz in ON_EVERY_STEP {
                for step in StepSize::ALL {
                    let mut record = plain(hz)?;
                    (record.receive_step, record.transmit_step) = (step, step);
                    if !fits_a_vfo(&record) {
                        continue;
                    }
                    let what = format!("{hz} with {step} after {before} on band {band}");
                    let _start = radio.set_channel_record(band, &plain(before)?).await?;
                    let result = radio.set_channel_record(band, &record).await;
                    let _done = findings.value(&what, result);
                    findings.equal(&what, radio.get_channel_record(band).await, &record);
                }
            }
        }
    }
    Ok(())
}

/// A channel as it was sent to the radio, and as the radio returned it.
struct Written {
    sent: CatMemoryChannelRecord,
    returned: CatMemoryChannelRecord,
}

/// The channels that [`channels_hold_every_record`] stored, by number.
pub(crate) struct Stored(BTreeMap<u16, Written>);

/// Records for memory channels: every range, different frequencies for
/// receiving and transmitting, and as many variants as there is room for.
fn channel_records() -> Result<Vec<CatMemoryChannelRecord>, Failure> {
    let mut records = Vec::new();
    for hz in RANGES.into_iter().flatten() {
        records.push(plain(hz)?);
    }
    for (receive, transmit) in [
        (145_000_000, 146_000_000),
        (440_000_000, 145_000_000),
        (223_500_000, 440_000_000),
        (162_550_000, 145_000_000),
        (300_000_000, 146_000_000),
    ] {
        let own = TransmitSetting::Split(Frequency::new(transmit)?);
        for reverse in [false, true] {
            let simplex = ShiftDirection::Simplex;
            records.push(with_fields(&plain(receive)?, own, simplex, reverse)?);
        }
    }
    for hz in ON_EVERY_STEP {
        records.extend(variants(hz)?);
    }
    let lockouts = [false, true].into_iter().cycle();
    let channels = records
        .into_iter()
        .zip(lockouts)
        .map(|(record, lockout)| CatMemoryChannelRecord::from_channel(record, lockout));
    Ok(channels.collect())
}

/// What a channel holds before [`store`] writes to it: every third the plain
/// record, and the others nothing.
fn before(number: u16) -> Result<Option<CatMemoryChannelRecord>, Failure> {
    if number.is_multiple_of(3) {
        let record = CatMemoryChannelRecord::from_channel(plain(146_520_000)?, false);
        Ok(Some(record))
    } else {
        Ok(None)
    }
}

/// Store as many records as there are channels, from channel 0 on.
async fn store<T: Transport>(
    radio: &mut Radio<T>,
    records: Vec<CatMemoryChannelRecord>,
    findings: &mut Findings,
) -> Result<BTreeMap<u16, Written>, Failure> {
    let mut stored = BTreeMap::new();
    for (number, record) in (0_u16..1000).zip(records) {
        let what = format!("channel {number}: {}", record.to_wire_fields());
        let fits = fits_a_channel(&record.channel);
        let address = MemoryChannelAddress::regular(number)?;
        if let Some(before) = before(number)? {
            let _kept = radio.write_memory_channel(address, before).await?;
        } else if radio.get_memory_channel(address).await?.is_some() {
            radio.clear_memory_channel(address).await?;
        }
        let sent = record.clone();
        let result = radio.write_memory_channel(address, record).await;
        if fits {
            if let Some(returned) = findings.value(what, result) {
                let _none = stored.insert(number, Written { sent, returned });
            }
        } else {
            findings.refused(what, result);
        }
    }
    Ok(stored)
}

/// Recall channels on a band, and compare what it shows: all that differ in
/// their frequencies, and a part of the others.
async fn recall<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    stored: &BTreeMap<u16, Written>,
    findings: &mut Findings,
) -> TestResult {
    let recalled = |number: &u16| *number < 50 || number.is_multiple_of(5);
    for (number, written) in stored.iter().filter(|(number, _)| recalled(number)) {
        let expected = &written.returned.channel;
        let what = format!("channel {number} on band {band}");
        let address = MemoryChannelAddress::regular(*number)?;
        let result = radio.recall_channel(band, address).await;
        if band.receives(expected.receive_frequency) {
            let _done = findings.value(&what, result);
            let shown = radio.get_channel_record(band).await;
            findings.equal(&what, shown, expected);
        } else {
            findings.refused(&what, result);
        }
    }
    radio.set_tuning_mode(band, TuningMode::Vfo).await?;
    Ok(())
}

/// The regular channels take every record, both bands recall them, and three
/// are cleared again. [`Stored::compare`] checks the memory after that.
pub(crate) async fn channels_hold_every_record<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> Result<Stored, Failure> {
    let mut stored = store(radio, channel_records()?, findings).await?;
    for band in BANDS {
        recall(radio, band, &stored, findings).await?;
    }
    for number in [3, 200, 600] {
        let address = MemoryChannelAddress::regular(number)?;
        let cleared = radio.clear_memory_channel(address).await;
        let _done = findings.value(format!("clear channel {number}"), cleared);
        findings.equal("cleared", radio.get_memory_channel(address).await, &None);
        let _record = stored.remove(&number);
    }
    Ok(Stored(stored))
}

impl Stored {
    /// Compare the channels in the memory with those that the library stores for
    /// the same records.
    pub(crate) fn compare(&self, memory: &Configuration, findings: &mut Findings) -> TestResult {
        let channels = Channels::read(memory)?;
        let mut own = channels.clone();
        for (number, Written { sent, returned }) in &self.0 {
            let address = MemoryChannelAddress::regular(*number)?;
            own.clear(address);
            if let Some(before) = before(*number)? {
                own.set(address, before)?;
            }
            own.set(address, sent.clone())?;

            let (entry, own) = (channels.entry(address)?, own.entry(address)?);
            let what = format!("channel {number} in the memory");
            findings.holds(entry == own, format!("{what}: {entry:?} not {own:?}"));
            let channel = entry.record().ok_or("a stored channel is empty")?;
            findings.equal(&what, channel.cat_record(), &returned.channel);
        }
        Ok(())
    }
}

/// The channels that hold the ends of a program scan are written by command.
/// The priority channel is not.
pub(crate) async fn program_scan_channels_are_written<T: Transport>(
    radio: &mut Radio<T>,
    findings: &mut Findings,
) -> TestResult {
    for index in 0..50 {
        let record = plain(144_000_000 + 5_000 * u32::from(index))?;
        let record = CatMemoryChannelRecord::from_channel(record, false);
        for address in [
            MemoryChannelAddress::program_scan_lower(index)?,
            MemoryChannelAddress::program_scan_upper(index)?,
        ] {
            let result = radio.write_memory_channel(address, record.clone()).await;
            findings.equal(address, result, &record);
        }
    }
    let record = CatMemoryChannelRecord::from_channel(plain(146_520_000)?, false);
    let priority = MemoryChannelAddress::Priority;
    let result = radio.write_memory_channel(priority, record).await;
    findings.refused(priority, result);
    Ok(())
}
