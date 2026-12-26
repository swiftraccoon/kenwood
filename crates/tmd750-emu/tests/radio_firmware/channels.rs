//! VFO records and memory channels, with every field over its whole range.

use std::collections::BTreeMap;

use kenwood_tmd750::types::{
    Band, BandCode, CatChannelRecord, CatMemoryChannelRecord, CrossToneField, DcsCode, DigitalCode,
    DigitalSquelch, Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode,
    ShiftDirection, StepSize, StoredChannel, ToneCode, ToneMode, TransmitSetting, TuningMode,
    UrCallsign,
};
use kenwood_tmd750::{Channels, Configuration, Radio};
use tmd750_emu::radio::{Connection, Port};

use crate::support::{Failure, Findings, TestResult, connect, new_radio, read_memory, switch_on};

/// Frequencies that are a multiple of every evenly spaced step.
const ON_EVERY_STEP: [u32; 3] = [145_800_000, 223_200_000, 440_100_000];

/// First and last frequency of each range, on 5 kHz steps, and whether band A
/// receives it. Band B receives them all.
const RANGES: [(u32, u32, bool); 8] = [
    (108_000_000, 117_995_000, true),
    (118_000_000, 135_995_000, true),
    (136_000_000, 173_995_000, true),
    (174_000_000, 215_995_000, false),
    (216_000_000, 259_995_000, true),
    (260_000_000, 409_995_000, false),
    (410_000_000, 469_995_000, true),
    (470_000_000, 523_995_000, false),
];

/// Destination callsigns of every form.
const DESTINATIONS: [&str; 9] = [
    "", "CQCQCQ", "W1AW", "W1AW   A", "/W1AW  G", " ABC", "ABCDEFGH", "       U", "/W1AW Z",
];

/// A simplex FM record without a tone.
pub(crate) fn plain(hz: u32) -> Result<CatChannelRecord, Failure> {
    Ok(CatChannelRecord {
        receive_frequency: Frequency::new(hz)?,
        transmit: TransmitSetting::Offset(OffsetFrequency::new(600_000)?),
        receive_step: StepSize::Hz5000,
        transmit_step: StepSize::Hz5000,
        mode: OperatingMode::Fm,
        tone_mode: ToneMode::Off,
        reverse: false,
        shift: ShiftDirection::Simplex,
        tone_code: ToneCode::new(8)?,
        ctcss_code: ToneCode::new(8)?,
        dcs_code: DcsCode::new(0)?,
        cross_tone: CrossToneField::new(0)?,
        ur_call: UrCallsign::new("CQCQCQ")?,
        digital_squelch: DigitalSquelch::Off,
        digital_code: DigitalCode::new(0)?,
    })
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
    add_frequency_fields(&mut add)?;
    add_tone_fields(&mut add)?;
    add_digital_fields(&mut add)?;
    Ok(records)
}

/// Takes a change to the plain record.
type Add<'a> = dyn FnMut(&dyn Fn(&mut CatChannelRecord)) + 'a;

fn add_frequency_fields(add: &mut Add<'_>) -> TestResult {
    for hz in [0, 50_000, 1_600_000, 5_000_000, 7_600_000, 29_950_000] {
        let offset = TransmitSetting::Offset(OffsetFrequency::new(hz)?);
        add(&|record| record.transmit = offset);
    }
    for step in StepSize::ALL {
        add(&|record| record.receive_step = step);
        add(&|record| record.transmit_step = step);
    }
    for shift in [ShiftDirection::Plus, ShiftDirection::Minus] {
        for reverse in [false, true] {
            add(&|record| (record.shift, record.reverse) = (shift, reverse));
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

/// Whether a VFO outside the airband takes the record. The 8.33 kHz step is
/// for receiving in the airband.
fn fits_a_vfo(record: &CatChannelRecord) -> bool {
    record.receive_step != StepSize::Hz8330 && record.cross_tone.as_raw() <= 3
}

/// Whether a memory channel takes the record.
const fn fits_a_channel(record: &CatChannelRecord) -> bool {
    record.cross_tone.as_raw() <= 8
}

/// Every record of [`variants`], and both ends of each frequency range.
async fn check_vfo_records(band: Band) -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
    for (first, last, on_a) in RANGES {
        for hz in [first, last] {
            let result = radio.set_channel_record(band, &plain(hz)?).await;
            if on_a || band == Band::B {
                let _done = findings.value(format!("{hz} on band {band}"), result);
            } else {
                findings.refused(format!("{hz} on band {band}"), result);
            }
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires TMD750_V102_RELEASE"]
async fn band_a_takes_every_vfo_record() -> TestResult {
    check_vfo_records(Band::A).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires TMD750_V102_RELEASE"]
async fn band_b_takes_every_vfo_record() -> TestResult {
    check_vfo_records(Band::B).await
}

/// A channel as it was sent to the radio, and as the radio returned it.
struct Written {
    sent: CatMemoryChannelRecord,
    returned: CatMemoryChannelRecord,
}

/// The channels by number.
type Stored = BTreeMap<u16, Written>;

/// Records for memory channels: every variant, every range, and different
/// frequencies for receiving and transmitting.
fn channel_records() -> Result<Vec<CatMemoryChannelRecord>, Failure> {
    let mut records = Vec::new();
    for hz in ON_EVERY_STEP {
        records.extend(variants(hz)?);
    }
    for (first, last, _on_a) in RANGES {
        records.extend([plain(first)?, plain(last)?]);
    }
    for (receive, transmit) in [
        (145_000_000, 146_000_000),
        (440_000_000, 145_000_000),
        (223_500_000, 440_000_000),
        (162_550_000, 145_000_000),
        (300_000_000, 146_000_000),
    ] {
        records.push(CatChannelRecord {
            transmit: TransmitSetting::Split(Frequency::new(transmit)?),
            ..plain(receive)?
        });
    }
    let lockouts = [false, true].into_iter().cycle();
    let channels = records
        .into_iter()
        .zip(lockouts)
        .map(|(record, lockout)| CatMemoryChannelRecord::from_channel(record, lockout));
    Ok(channels.collect())
}

/// Store as many records as there are channels, from channel 0 on.
async fn store(
    radio: &mut Radio<Connection>,
    records: Vec<CatMemoryChannelRecord>,
    findings: &mut Findings,
) -> Result<Stored, Failure> {
    let mut stored = Stored::new();
    for (number, record) in (0_u16..1000).zip(records) {
        let what = format!("channel {number}: {}", record.to_wire_fields());
        let fits = fits_a_channel(&record.channel);
        let address = MemoryChannelAddress::regular(number)?;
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

/// Recall a part of the channels on a band, and compare what it shows.
async fn recall(
    radio: &mut Radio<Connection>,
    band: Band,
    stored: &Stored,
    findings: &mut Findings,
) -> TestResult {
    radio.set_tuning_mode(band, TuningMode::Memory).await?;
    for (number, written) in stored.iter().step_by(7) {
        let expected = &written.returned.channel;
        let hz = expected.receive_frequency.as_hz();
        let on_band_a = RANGES
            .iter()
            .any(|(first, last, on_a)| *on_a && (*first..=*last).contains(&hz));
        let what = format!("channel {number} on band {band}");
        let address = MemoryChannelAddress::regular(*number)?;
        let result = radio.recall_memory_channel(band, address).await;
        if band == Band::B || on_band_a {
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

/// Compare the bytes in the memory with those that the library would write.
fn compare_bytes(memory: &Configuration, stored: &Stored, findings: &mut Findings) -> TestResult {
    let channels = Channels::read(memory)?;
    for (number, Written { sent, returned }) in stored {
        let entry = channels.entry(MemoryChannelAddress::regular(*number)?)?;
        let channel = entry.record().ok_or("a stored channel is empty")?;
        let what = format!("channel {number} in the memory");
        findings.equal(&what, channel.cat_record(), &returned.channel);
        let bytes = channel.to_bytes();
        let own_bytes = StoredChannel::from_cat_record(sent)?.to_bytes();
        findings.holds(
            own_bytes == bytes,
            format!("{what}: {bytes:02x?} not {own_bytes:02x?}"),
        );
        let flag = entry.flag();
        let band = BandCode::for_frequency(sent.channel.receive_frequency);
        findings.holds(
            flag.band() == Some(band)
                && flag.scan_lockout() == sent.scan_lockout
                && u16::from(flag.group()) == number / 100,
            format!("{what}: {flag:?}"),
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires TMD750_V102_RELEASE"]
async fn memory_channels_hold_every_record() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut stored = store(&mut radio, channel_records()?, &mut findings).await?;
    for band in [Band::A, Band::B] {
        recall(&mut radio, band, &stored, &mut findings).await?;
    }
    for number in [3, 200, 600] {
        let address = MemoryChannelAddress::regular(number)?;
        let cleared = radio.clear_memory_channel(address).await;
        let _done = findings.value(format!("clear channel {number}"), cleared);
        findings.equal("cleared", radio.get_memory_channel(address).await, &None);
        let _record = stored.remove(&number);
    }
    drop(radio);
    let memory = read_memory(&emulated).await?;
    compare_bytes(&memory, &stored, &mut findings)?;
    findings.conclude()
}

/// The channels with names of their own: those that hold the ends of a
/// program scan can be written by command, the priority channel cannot.
#[tokio::test(start_paused = true)]
#[ignore = "requires TMD750_V102_RELEASE"]
async fn program_scan_channels_are_written_and_the_priority_channel_is_not() -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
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
    findings.conclude()
}
