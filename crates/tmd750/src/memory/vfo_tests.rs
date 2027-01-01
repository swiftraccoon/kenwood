use super::*;
use crate::memory::ChangedPage;
use crate::memory::configuration::fixture::{filled, standard};
use crate::types::{Address, MemoryChannelAddress, TransmitSetting};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The record that band A used in VFO mode in a firmware 1.02 backup.
const VFO_A_BYTES: [u8; 40] = [
    0x70, 0x6C, 0xA7, 0x08, 0xC0, 0x27, 0x09, 0x00, 0x22, 0x01, 0x02, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// The one of band B in the same backup.
const VFO_B_BYTES: [u8; 40] = [
    0xE0, 0x03, 0x4B, 0x0D, 0x00, 0x6A, 0x18, 0x00, 0x88, 0x01, 0x00, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// The A 430 MHz VFO band record in the same backup: 446.000 MHz, simplex,
/// a 5 MHz offset and 25 kHz steps.
const A430_BYTES: [u8; 40] = [
    0x80, 0x6B, 0x95, 0x1A, 0x40, 0x4B, 0x4C, 0x00, 0x99, 0x01, 0x00, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// The B 430 MHz VFO band record in the same backup: the A 430 MHz record
/// at 440.000 MHz.
const B430_BYTES: [u8; 40] = [
    0x00, 0xDE, 0x39, 0x1A, 0x40, 0x4B, 0x4C, 0x00, 0x99, 0x01, 0x00, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// The segment table of band B in the same backup: a step and a mode for each
/// of the seventeen segments.
const SEGMENT_BYTES: [u8; 34] = [
    0x06, 0x02, 0x02, 0x00, 0x02, 0x00, 0x02, 0x00, 0x0B, 0x00, 0x06, 0x00, 0x08, 0x00, 0x06, 0x00,
    0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x09, 0x00, 0x06, 0x00,
    0x0B, 0x00,
];

/// The `FO` record that each band reported while those records were stored.
const FO_A: &str = "0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
const FO_B: &str = "0223020000,0001600000,8,8,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";

/// Where the records of the ten VFO bands are, from `0x50200` on.
const OFFSETS: [u32; 10] = [0, 48, 96, 144, 256, 304, 352, 400, 448, 512];

/// Receive frequency of each VFO band record in that backup.
const BAND_HZ: [u32; 10] = [
    118_000_000,
    145_190_000,
    223_000_000,
    446_000_000,
    118_000_000,
    144_000_000,
    180_750_000,
    223_020_000,
    440_000_000,
    523_000_000,
];

/// The stored limit pairs, in megahertz: lower bound and end.
const LIMITS_MHZ: [(u32, u32); 10] = [
    (108, 136),
    (136, 174),
    (216, 260),
    (410, 470),
    (108, 136),
    (136, 174),
    (174, 216),
    (216, 410),
    (410, 470),
    (470, 524),
];

/// A record of band A with `hz` as its receive frequency.
fn record_at(hz: u32) -> [u8; 40] {
    with_frequency(VFO_A_BYTES, hz)
}

/// A standard backup of `0x42` with this VFO memory in `profile`. Both bands
/// are in VFO mode, and band A was on channel 005 before.
fn bench(profile: Profile) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0x42)?;
    let base = profile.offset();
    memory.put(base + 0x5_0100, &VFO_A_BYTES)?;
    memory.put(base + 0x5_0128, &VFO_B_BYTES)?;
    memory.put(base + 0x5_0150, &[5, 0, 0, 0, 1])?;
    memory.put(base + 0x5_0160, &[0, 0, 0, 0, 7])?;
    for (index, (offset, hz)) in OFFSETS.into_iter().zip(BAND_HZ).enumerate() {
        let record = match index {
            1 => VFO_A_BYTES,
            3 => A430_BYTES,
            7 => VFO_B_BYTES,
            8 => B430_BYTES,
            _ => record_at(hz),
        };
        memory.put(base + 0x5_0200 + offset, &record)?;
        memory.put(base + 0x5_0200 + offset + 40, &[0xFF; 8])?;
    }
    for (index, (lower, end)) in (0_u32..).zip(LIMITS_MHZ) {
        let address = base + 0x5_0488 + 8 * index;
        memory.put(address, &(lower * 1_000_000).to_le_bytes())?;
        memory.put(address + 4, &(end * 1_000_000).to_le_bytes())?;
    }
    memory.put(base + 0x5_04DA, &SEGMENT_BYTES)?;
    memory.put(base + 0x5_0513, &[1])?;
    Ok(memory)
}

/// The VFO memory of the bench backup.
fn bench_vfo() -> Result<VfoMemory, Box<dyn std::error::Error>> {
    Ok(VfoMemory::read(&bench(Profile::PmOff)?, Profile::PmOff)?)
}

/// What `before` holds after `vfo` was stored in it.
fn with(before: &Configuration, vfo: &VfoMemory) -> Result<Configuration, VfoError> {
    let mut after = before.clone();
    vfo.store(&mut after)?;
    Ok(after)
}

/// `bytes` with `hz` as the receive frequency.
fn with_frequency(mut bytes: [u8; 40], hz: u32) -> [u8; 40] {
    for (destination, source) in bytes.iter_mut().zip(hz.to_le_bytes()) {
        *destination = source;
    }
    bytes
}

fn frequency(hz: u32) -> Result<Frequency, Box<dyn std::error::Error>> {
    Ok(Frequency::new(hz)?)
}

/// What tuning a band in VFO mode returns.
const fn at_once(vfo_band: VfoBand) -> Tuned {
    Tuned {
        vfo_band,
        tuning_mode: TuningMode::Vfo,
    }
}

#[test]
fn vfo_bands_follow_the_stored_layout() -> TestResult {
    for (index, band) in (0_u8..).zip(VfoBand::ALL) {
        assert_eq!(band.index(), index, "{band}");
        assert_eq!(VfoBand::from_index(index), Some(band), "{band}");
        let offset = OFFSETS.get(usize::from(index)).ok_or("an offset")?;
        assert_eq!(
            band.record(Profile::PmOff).start(),
            0x5_0200 + offset,
            "{band}"
        );
        let limits = 0x5_0488 + 8 * u32::from(index);
        assert_eq!(
            band.limits(Profile::PmOff),
            Region::new(limits, limits + 8)?,
            "{band}"
        );
        assert_eq!(
            band.record(Profile::Pm1),
            band.record(Profile::PmOff).offset_by(8192)?,
            "{band}"
        );
        assert_eq!(
            band.band(),
            if index < 4 { Band::A } else { Band::B },
            "{band}"
        );
    }
    assert_eq!(VfoBand::from_index(10), None, "there are ten");
    assert_eq!(VfoBand::B200And300.to_string(), "B 200 & 300 MHz", "text");
    Ok(())
}

#[test]
fn a_vfo_memory_that_was_not_read_is_neither_read_nor_stored() -> TestResult {
    let regions = VfoMemory::regions(Profile::Pm3);
    let [vfo, setting] = regions.as_slice() else {
        return Err("the VFO memory and a setting".into());
    };
    let bench = bench(Profile::Pm3)?;
    let part = |region: &Region| -> Result<Configuration, Box<dyn std::error::Error>> {
        let mut part = filled(&[*region], 0)?;
        part.bytes_mut(*region)?
            .copy_from_slice(bench.bytes(*region)?);
        Ok(part)
    };
    let mut without_setting = part(vfo)?;
    let missing = |region: &Region| VfoError::NotRead(NotRead { region: *region });
    assert_eq!(
        VfoMemory::read(&without_setting, Profile::Pm3),
        Err(missing(setting)),
        "the setting was not read"
    );
    let memory = VfoMemory::read(&bench, Profile::Pm3)?;
    memory.store(&mut without_setting)?;
    assert_eq!(
        memory.store(&mut part(setting)?),
        Err(missing(vfo)),
        "nothing but the setting was read"
    );
    Ok(())
}

#[test]
fn pm_offs_memory_decodes_to_what_fo_reported() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let memory = VfoMemory::read(&before, Profile::PmOff)?;
    let reported = |band| memory.in_use(band).cat_record();
    assert_eq!(reported(Band::A)?.to_wire_fields(), FO_A, "band A");
    assert_eq!(reported(Band::B)?.to_wire_fields(), FO_B, "band B");
    for (band, vfo_band) in [(Band::A, VfoBand::A144), (Band::B, VfoBand::B200And300)] {
        assert_eq!(memory.tuning_mode(band), TuningMode::Vfo, "{band}");
        assert_eq!(memory.selected(band), vfo_band, "{band}");
        assert_eq!(memory.vfo(band), memory.in_use(band), "{band}");
        assert_eq!(
            memory.band(vfo_band).record(),
            memory.in_use(band),
            "{band}"
        );
    }
    for ((band, hz), (lower, end)) in VfoBand::ALL.into_iter().zip(BAND_HZ).zip(LIMITS_MHZ) {
        let stored = memory.band(band);
        assert_eq!(stored.band(), band, "{band}");
        assert_eq!(stored.record().receive_frequency.as_hz(), hz, "{band}");
        let limits = stored.limits();
        assert_eq!(
            (
                u32::from(limits.lower_mhz()),
                u32::from(limits.upper_mhz()) + 1
            ),
            (lower, end),
            "{band}"
        );
    }
    assert_eq!(with(&before, &memory)?, before, "nothing changed");
    Ok(())
}

/// The state bytes as the radio stores them: the CALL flag counts before the
/// mode, which then is the one from which the band went to its CALL channel.
#[test]
fn the_mode_of_a_band_is_read_from_its_state() -> TestResult {
    let mut memory = bench(Profile::PmOff)?;
    for (call, mode, expected) in [
        (0, 0, TuningMode::Vfo),
        (0, 1, TuningMode::Memory),
        (0, 2, TuningMode::DStarRepeater),
        (1, 0, TuningMode::Call),
        (1, 1, TuningMode::Call),
        (1, 2, TuningMode::Call),
    ] {
        memory.put(0x5_0162, &[call, mode])?;
        let vfo = VfoMemory::read(&memory, Profile::PmOff)?;
        assert_eq!(vfo.tuning_mode(Band::B), expected, "{call} {mode}");
        assert_eq!(vfo.tuning_mode(Band::A), TuningMode::Vfo, "band A stays");
        assert_eq!(with(&memory, &vfo)?, memory, "nothing changed");
    }
    memory.put(0x5_0162, &[0, 3])?;
    let error = VfoError::TuningMode {
        band: Band::B,
        value: 3,
    };
    assert_eq!(
        VfoMemory::read(&memory, Profile::PmOff),
        Err(error.clone()),
        "there is no fourth mode"
    );
    assert_eq!(
        error.to_string(),
        "band B has the stored mode 3, which is not VFO, Memory or DR",
        "the message"
    );
    Ok(())
}

#[test]
fn the_memory_channel_of_a_band_is_named() -> TestResult {
    let mut memory = bench(Profile::PmOff)?;
    let address = CurrentMemorySelector::Address;
    let weather = |number| WeatherChannel::new(number).map(CurrentMemorySelector::Weather);
    for (number, expected) in [
        (0, Some(address(MemoryChannelAddress::regular(0)?))),
        (999, Some(address(MemoryChannelAddress::regular(999)?))),
        (
            1014,
            Some(address(MemoryChannelAddress::program_scan_lower(7)?)),
        ),
        (
            1015,
            Some(address(MemoryChannelAddress::program_scan_upper(7)?)),
        ),
        (1100, Some(address(MemoryChannelAddress::Priority))),
        (1101, Some(CurrentMemorySelector::Aprs)),
        (1102, Some(weather(1)?)),
        (1111, Some(weather(10)?)),
        (1112, None),
        (0xFFFF, None),
    ] {
        memory.put(0x5_0150, &u16::to_le_bytes(number))?;
        let vfo = VfoMemory::read(&memory, Profile::PmOff)?;
        assert_eq!(vfo.memory_channel(Band::A), expected, "{number}");
        assert_eq!(with(&memory, &vfo)?, memory, "nothing changed");
    }
    Ok(())
}

#[test]
fn tuning_selects_the_vfo_band_and_writes_only_its_records() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let mut record = memory.vfo(Band::A).clone();
    record.receive_frequency = frequency(446_100_000)?;
    assert_eq!(
        memory.tune(Band::A, record.clone())?,
        at_once(VfoBand::A430),
        "band A is in VFO mode"
    );
    assert_eq!(memory.selected(Band::A), VfoBand::A430, "the VFO band");
    assert_eq!(memory.in_use(Band::A), &record, "used at once");
    assert_eq!(memory.band(VfoBand::A430).record(), &record, "and kept");
    let mut expected = before.clone();
    expected.put(0x5_0100, &record.to_bytes())?;
    expected.put(0x5_0154, &[3])?;
    expected.put(0x5_0290, &record.to_bytes())?;
    let after = with(&before, &memory)?;
    assert_eq!(after, expected, "the changed bytes");
    let pages: Vec<Address> = before
        .replacements(&after)?
        .iter()
        .map(|replacement| replacement.page().address())
        .collect();
    assert_eq!(
        pages,
        [Address::new(0x5_0100)?, Address::new(0x5_0200)?],
        "the changed pages"
    );
    let mut beyond = record;
    beyond.receive_frequency = frequency(523_000_000)?;
    let unchanged = memory.clone();
    assert_eq!(
        memory.tune(Band::A, beyond),
        Err(VfoError::OutsideLimits {
            band: Band::A,
            hz: 523_000_000
        }),
        "band A does not go there"
    );
    assert_eq!(memory, unchanged, "an error changes nothing");
    Ok(())
}

#[test]
fn tuning_leaves_a_band_on_its_channel() -> TestResult {
    for (state, mode) in [
        ([5, 0, 0, 1, 1], TuningMode::Memory),
        ([5, 0, 1, 0, 1], TuningMode::Call),
        ([5, 0, 0, 2, 1], TuningMode::DStarRepeater),
    ] {
        let mut before = bench(Profile::PmOff)?;
        let channel = record_at(146_520_000);
        before.put(0x5_0100, &channel)?;
        before.put(0x5_0150, &state)?;
        let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
        assert_eq!(
            memory.vfo(Band::A).to_bytes(),
            VFO_A_BYTES,
            "{mode}: the VFO is not the channel"
        );
        let record = StoredChannel::from_bytes(&with_frequency(A430_BYTES, 445_000_000))?;
        assert_eq!(
            memory.tune_frequency(Band::A, frequency(445_000_000)?)?,
            Tuned {
                vfo_band: VfoBand::A430,
                tuning_mode: mode
            },
            "the mode is told"
        );
        assert_eq!(memory.tuning_mode(Band::A), mode, "it stays");
        assert_eq!(memory.in_use(Band::A).to_bytes(), channel, "{mode}");
        assert_eq!(memory.vfo(Band::A), &record, "{mode}: the VFO");
        let mut expected = before.clone();
        expected.put(0x5_0154, &[3])?;
        expected.put(0x5_0290, &record.to_bytes())?;
        assert_eq!(with(&before, &memory)?, expected, "{mode}: the bytes");

        memory.switch_to_vfo(Band::A);
        assert_eq!(memory.tuning_mode(Band::A), TuningMode::Vfo, "{mode}");
        assert_eq!(memory.in_use(Band::A), &record, "{mode}: now in use");
        expected.put(0x5_0100, &record.to_bytes())?;
        expected.put(0x5_0152, &[0, 0])?;
        assert_eq!(with(&before, &memory)?, expected, "{mode}: the bytes");
        let vfo = memory.clone();
        memory.switch_to_vfo(Band::A);
        assert_eq!(memory, vfo, "a band in VFO mode stays as it is");
    }
    Ok(())
}

/// In VFO mode the radio overwrites the record of the VFO band with the one in
/// use, so the two may differ in what it stored.
#[test]
fn the_record_in_use_is_the_vfo_in_vfo_mode() -> TestResult {
    let mut before = bench(Profile::PmOff)?;
    before.put(0x5_0100, &record_at(146_520_000))?;
    let memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.vfo(Band::A).receive_frequency.as_hz(),
        146_520_000,
        "the record in use counts"
    );
    let (_, record) = memory.frequency_record(Band::A, frequency(145_000_000)?)?;
    assert_eq!(
        record.to_bytes(),
        {
            let mut bytes = record_at(145_000_000);
            bytes[10] = 0;
            bytes
        },
        "and tuning goes on from it"
    );
    Ok(())
}

#[test]
fn the_pages_of_a_vfo_are_those_it_is_read_from() {
    let addresses = |band| -> Vec<u32> {
        VfoMemory::vfo_pages(Profile::Pm1, band)
            .into_iter()
            .map(|page| page.address().as_u32())
            .collect()
    };
    assert_eq!(addresses(Band::A), [0x5_2100, 0x5_2200], "band A");
    assert_eq!(addresses(Band::B), [0x5_2100, 0x5_2300, 0x5_2400], "band B");
}

#[test]
fn a_band_record_edit_keeps_the_record_in_use_in_step() -> TestResult {
    let mut memory = bench_vfo()?;
    let mut unselected = memory.band(VfoBand::B430).record().clone();
    unselected.receive_frequency = frequency(441_000_000)?;
    memory.set_band_record(VfoBand::B430, unselected)?;
    assert_eq!(
        memory.in_use(Band::B).receive_frequency.as_hz(),
        223_020_000,
        "band B is not tuned to that VFO band"
    );
    let mut selected = memory.vfo(Band::B).clone();
    selected.receive_frequency = frequency(223_040_000)?;
    memory.set_band_record(VfoBand::B200And300, selected.clone())?;
    assert_eq!(memory.in_use(Band::B), &selected, "it is tuned to this one");
    let mut outside = selected;
    outside.receive_frequency = frequency(146_520_000)?;
    let result = memory.set_band_record(VfoBand::B200And300, outside);
    assert!(
        matches!(result, Err(VfoError::OutsideLimits { band: Band::B, .. })),
        "{result:?}"
    );

    let mut channel = bench(Profile::PmOff)?;
    channel.put(0x5_0163, &[1])?;
    let mut memory = VfoMemory::read(&channel, Profile::PmOff)?;
    let before = memory.in_use(Band::B).clone();
    let mut record = memory.vfo(Band::B).clone();
    record.receive_frequency = frequency(223_040_000)?;
    memory.set_band_record(VfoBand::B200And300, record.clone())?;
    assert_eq!(memory.in_use(Band::B), &before, "a channel stays in use");
    assert_eq!(memory.vfo(Band::B), &record, "the VFO has the record");
    Ok(())
}

#[test]
fn limits_stay_inside_their_band_and_around_stored_records() -> TestResult {
    assert!(
        VfoLimits::new(VfoBand::A144, 136, 173).is_ok(),
        "the widest"
    );
    for (lower, upper) in [(135, 150), (140, 139), (140, 174)] {
        assert_eq!(
            VfoLimits::new(VfoBand::A144, lower, upper),
            Err(VfoError::InvalidLimits {
                band: VfoBand::A144,
                lower_mhz: lower,
                upper_mhz: upper
            }),
            "{lower} to {upper}"
        );
    }
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.set_limits(VfoBand::A144, 146, 150),
        Err(VfoError::LimitsExcludeRecord {
            band: VfoBand::A144
        }),
        "the VFO is at 145.190 MHz"
    );
    memory.set_limits(VfoBand::A144, 144, 147)?;
    let limits = memory.band(VfoBand::A144).limits();
    assert!(limits.contains(frequency(147_995_000)?), "the last MHz");
    assert!(!limits.contains(frequency(148_000_000)?), "the next one");
    let mut expected = before.clone();
    expected.put(0x5_0490, &144_000_000_u32.to_le_bytes())?;
    expected.put(0x5_0494, &148_000_000_u32.to_le_bytes())?;
    assert_eq!(with(&before, &memory)?, expected, "the changed bytes");
    Ok(())
}

#[test]
fn malformed_selections_and_limits_are_refused() -> TestResult {
    let mut crossed = bench(Profile::PmOff)?;
    crossed.put(0x5_0154, &[7])?;
    assert_eq!(
        VfoMemory::read(&crossed, Profile::PmOff),
        Err(VfoError::Selection {
            band: Band::A,
            index: 7
        }),
        "a VFO band of band B"
    );
    for (lower, end) in [
        (108_500_000_u32, 136_000_000_u32),
        (100_000_000, 136_000_000),
    ] {
        let mut odd = bench(Profile::PmOff)?;
        odd.put(0x5_0488, &lower.to_le_bytes())?;
        odd.put(0x5_048C, &end.to_le_bytes())?;
        assert_eq!(
            VfoMemory::read(&odd, Profile::PmOff),
            Err(VfoError::MalformedLimits {
                band: VfoBand::A118,
                lower,
                end
            }),
            "{lower} to {end}"
        );
    }
    Ok(())
}

#[test]
fn another_profile_reads_its_own_memory() -> TestResult {
    let mut before = bench(Profile::Pm2)?;
    before.put(2 * 8192 + 0x5_0100, &record_at(146_520_000))?;
    let mut memory = VfoMemory::read(&before, Profile::Pm2)?;
    assert_eq!(memory.profile(), Profile::Pm2, "the profile");
    assert_eq!(
        memory.in_use(Band::A).receive_frequency.as_hz(),
        146_520_000,
        "its record"
    );
    assert!(
        VfoMemory::read(&before, Profile::PmOff).is_err(),
        "PM Off holds no records"
    );
    memory.set_limits(VfoBand::BUhf, 500, 523)?;
    let mut expected = before.clone();
    expected.put(2 * 8192 + 0x5_04D0, &500_000_000_u32.to_le_bytes())?;
    assert_eq!(with(&before, &memory)?, expected, "the changed bytes");
    Ok(())
}

#[test]
fn band_b_segments_follow_the_stored_table() -> TestResult {
    let ranges: Vec<(u16, u16)> = StepSegment::ALL.map(StepSegment::range_mhz).to_vec();
    assert_eq!(ranges.len(), 17, "the segments");
    assert_eq!(ranges.first(), Some(&(108, 136)), "the first");
    assert_eq!(ranges.get(7..13), Some(&[(225, 410); 6][..]), "the equal");
    assert_eq!(ranges.last(), Some(&(470, 524)), "the last");
    let index = |hz| frequency(hz).map(|frequency| StepSegment::of(frequency).index());
    assert_eq!(index(223_020_000)?, 6, "223.020 MHz");
    assert_eq!(index(300_000_000)?, 7, "the first of the equal ones");
    assert_eq!(index(Frequency::MAX_HZ)?, 16, "the highest frequency");
    let [first, .., last] = StepSegment::ALL;
    assert_eq!(first.region(Profile::PmOff).start(), 0x5_04DA, "the first");
    assert_eq!(
        last.region(Profile::Pm1).start(),
        0x5_04FA + 8192,
        "the last"
    );
    let memory = bench_vfo()?;
    for (index, step, mode) in [
        (0, StepSize::Hz12500, SelectableMode::Am),
        (6, StepSize::Hz20000, SelectableMode::Fm),
        (7, StepSize::Hz12500, SelectableMode::Fm),
        (14, StepSize::Hz25000, SelectableMode::Fm),
    ] {
        let segment = StepSegment::new(index)?;
        assert_eq!(memory.segment_step(segment), Some(step), "{index}");
        assert_eq!(memory.segment_mode(segment), Some(mode), "{index}");
    }
    assert!(memory.auto_repeater_offset(), "the setting is on");
    Ok(())
}

/// The radio takes the four low bits of a step, and band B keeps its own step
/// and mode where a segment has none.
#[test]
fn a_segment_without_a_step_or_a_mode_changes_nothing() -> TestResult {
    let mut before = bench(Profile::PmOff)?;
    before.put(0x5_04E8, &[0xF5, 0x01])?;
    let segment = StepSegment::of(frequency(300_000_000)?);
    let memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.segment_step(segment),
        Some(StepSize::Hz10000),
        "the low bits"
    );
    assert_eq!(
        memory.segment_mode(segment),
        Some(SelectableMode::Dv),
        "the mode"
    );
    before.put(0x5_04E8, &[0x0D, 0x03])?;
    let memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(memory.segment_step(segment), None, "there is no step 13");
    assert_eq!(memory.segment_mode(segment), None, "nor a mode 3");
    let (_, record) = memory.frequency_record(Band::B, frequency(300_000_000)?)?;
    assert_eq!(
        record.to_bytes(),
        with_frequency(VFO_B_BYTES, 300_000_000),
        "the VFO keeps its own"
    );
    assert_eq!(with(&before, &memory)?, before, "the bytes stay");
    Ok(())
}

/// Each band's record in use after `FQ` set the frequency on firmware 1.02,
/// read from the next standard backup, from the bench memory.
#[test]
fn frequency_tuning_reproduces_what_fq_stored() -> TestResult {
    let memory = bench_vfo()?;
    let mut segment_step = with_frequency(VFO_B_BYTES, 300_000_000);
    segment_step[8] = 0x68;
    let cases = [
        (Band::B, 300_000_000, VfoBand::B200And300, segment_step),
        (
            Band::B,
            446_000_000,
            VfoBand::B430,
            with_frequency(B430_BYTES, 446_000_000),
        ),
        (
            Band::A,
            445_000_000,
            VfoBand::A430,
            with_frequency(A430_BYTES, 445_000_000),
        ),
    ];
    for (band, hz, vfo_band, expected) in cases {
        let (selected, record) = memory.frequency_record(band, frequency(hz)?)?;
        assert_eq!(selected, vfo_band, "{band} {hz}");
        assert_eq!(record.to_bytes(), expected, "{band} {hz}");
    }
    for (hz, shift) in [
        (147_000_000, ShiftDirection::Plus),
        (146_520_000, ShiftDirection::Simplex),
        (145_190_000, ShiftDirection::Minus),
    ] {
        let (selected, record) = memory.frequency_record(Band::A, frequency(hz)?)?;
        let vfo = memory.vfo(Band::A);
        assert_eq!(selected, VfoBand::A144, "{hz}");
        assert_eq!(record.shift(), shift, "{hz}");
        assert_eq!(record.transmit(), vfo.transmit(), "{hz}: the offset stays");
        assert_eq!(record.tone_mode, vfo.tone_mode, "{hz}: the tone stays");
    }
    assert_eq!(
        memory.frequency_record(Band::A, frequency(180_000_000)?),
        Err(VfoError::OutsideLimits {
            band: Band::A,
            hz: 180_000_000
        }),
        "band A has no VFO band there"
    );
    Ok(())
}

#[test]
fn a_frequency_tune_writes_the_bytes_fq_changed() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.tune_frequency(Band::B, frequency(446_000_000)?)?,
        at_once(VfoBand::B430),
        "band B is in VFO mode"
    );
    assert_eq!(memory.selected(Band::B), VfoBand::B430, "the VFO band");
    assert_eq!(
        memory.band(VfoBand::B430).record(),
        memory.in_use(Band::B),
        "one record in both places"
    );
    let after = with(&before, &memory)?;
    let radio: Vec<u32> = (0x5_0128..=0x5_012E)
        .chain([0x5_0130, 0x5_0164])
        .chain(0x5_03C0..=0x5_03C2)
        .collect();
    let changed: Vec<u32> = before
        .diff(&after)?
        .pages()
        .iter()
        .flat_map(ChangedPage::changes)
        .map(|byte| byte.address().as_u32())
        .collect();
    assert_eq!(changed, radio, "the changed bytes");
    Ok(())
}

#[test]
fn band_b_takes_the_mode_of_the_segment() -> TestResult {
    let mut before = bench(Profile::PmOff)?;
    // 144 to 148 MHz: 5 kHz and DV.
    before.put(0x5_04DE, &[0x02, 0x01])?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let mode =
        |memory: &VfoMemory, band, hz| -> Result<OperatingMode, Box<dyn std::error::Error>> {
            let (_, record) = memory.frequency_record(band, frequency(hz)?)?;
            Ok(record.mode.mode())
        };
    assert_eq!(
        mode(&memory, Band::B, 145_000_000)?,
        OperatingMode::Dv,
        "the segment"
    );
    assert_eq!(
        mode(&memory, Band::B, 149_000_000)?,
        OperatingMode::Fm,
        "the next segment"
    );
    assert_eq!(
        mode(&memory, Band::B, 118_100_000)?,
        OperatingMode::Am,
        "the segment below 136 MHz"
    );
    assert_eq!(
        mode(&memory, Band::A, 145_000_000)?,
        OperatingMode::Fm,
        "band A keeps its own mode"
    );

    // The segment remembers narrow FM as FM.
    let segment = StepSegment::of(frequency(223_020_000)?);
    for (selected, remembered) in [
        (SelectableMode::Nfm, SelectableMode::Fm),
        (SelectableMode::Dv, SelectableMode::Dv),
        (SelectableMode::Fm, SelectableMode::Fm),
        (SelectableMode::Am, SelectableMode::Am),
    ] {
        let mut record = memory.vfo(Band::B).clone();
        record.set_mode(selected);
        let _tuned = memory.tune(Band::B, record)?;
        assert_eq!(
            memory.segment_mode(segment),
            Some(remembered),
            "{selected:?} is remembered"
        );
        assert_eq!(
            mode(&memory, Band::B, 223_040_000)?,
            OperatingMode::from(selected),
            "{selected:?} after a new frequency"
        );
    }
    assert_eq!(
        with(&before, &memory)?.stored(0x5_04E6, 2)?,
        [StepSize::Hz20000.as_raw(), 2],
        "the bytes of the segment"
    );
    Ok(())
}

/// What the radio makes of each value of the byte with the mode, when band B is
/// tuned within a segment in FM and in DV: tried with the command `FQ` on
/// firmware 1.03.
#[test]
fn a_segment_in_fm_gives_narrow_fm_with_the_bit() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let start = memory.vfo(Band::B).clone();
    for (byte, in_fm, in_dv) in [
        (0x00, 0x00, 0x10),
        (0x08, 0x38, 0x18),
        (0x10, 0x00, 0x10),
        (0x18, 0x38, 0x18),
        (0x20, 0x00, 0x10),
        (0x28, 0x38, 0x18),
        (0x30, 0x00, 0x10),
        (0x38, 0x38, 0x18),
    ] {
        for (segment, expected) in [(SelectableMode::Fm, in_fm), (SelectableMode::Dv, in_dv)] {
            let mut record = start.clone();
            record.set_mode(segment);
            let _tuned = memory.tune(Band::B, record)?;
            let mut stored = with(&before, &memory)?;
            stored.put(0x5_0131, &[byte])?;
            let changed = VfoMemory::read(&stored, Profile::PmOff)?;
            let (_, tuned) = changed.frequency_record(Band::B, frequency(223_040_000)?)?;
            assert_eq!(
                tuned.to_bytes().get(9),
                Some(&expected),
                "{byte:02x} in a segment in {segment:?}"
            );
            let (_, on_a) = changed.frequency_record(Band::A, frequency(145_000_000)?)?;
            assert_eq!(
                on_a.to_bytes().get(9),
                Some(&1),
                "band A has no segments, so its byte stays"
            );
        }
    }
    Ok(())
}

#[test]
fn the_type_k_offset_plan_applies_only_where_the_radio_applies_it() -> TestResult {
    let shift = |hz| frequency(hz).map(type_k_shift);
    for (hz, expected) in [
        (136_000_000, Some(ShiftDirection::Simplex)),
        (145_099_999, Some(ShiftDirection::Simplex)),
        (145_100_000, Some(ShiftDirection::Minus)),
        (145_500_000, Some(ShiftDirection::Simplex)),
        (146_000_000, Some(ShiftDirection::Plus)),
        (146_400_000, Some(ShiftDirection::Simplex)),
        (146_600_000, Some(ShiftDirection::Minus)),
        (147_399_999, Some(ShiftDirection::Plus)),
        (147_600_000, Some(ShiftDirection::Minus)),
        (148_000_000, Some(ShiftDirection::Simplex)),
        (216_000_000, Some(ShiftDirection::Simplex)),
        (223_920_000, Some(ShiftDirection::Minus)),
        (225_000_000, Some(ShiftDirection::Simplex)),
        (442_000_000, Some(ShiftDirection::Plus)),
        (445_000_000, Some(ShiftDirection::Simplex)),
        (447_000_000, Some(ShiftDirection::Minus)),
        (450_000_000, Some(ShiftDirection::Simplex)),
        // The shift stays as it is.
        (135_999_999, None),
        (174_000_000, None),
        (215_999_999, None),
        (470_000_000, None),
    ] {
        assert_eq!(shift(hz)?, expected, "{hz}");
    }
    let mut stored = bench(Profile::PmOff)?;
    stored.put(0x5_0513, &[0])?;
    let off = VfoMemory::read(&stored, Profile::PmOff)?;
    assert!(!off.auto_repeater_offset(), "the setting is off");
    let (_, kept) = off.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift(), ShiftDirection::Minus, "the setting is off");
    Ok(())
}

#[test]
fn the_shift_stays_with_reverse_and_on_band_a_in_dv_mode() -> TestResult {
    let mut memory = bench_vfo()?;
    let mut digital = memory.vfo(Band::A).clone();
    let mut reversed = digital.clone();
    reversed.set_reverse(true)?;
    let _tuned = memory.tune(Band::A, reversed)?;
    let (_, kept) = memory.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift(), ShiftDirection::Minus, "with reverse on");
    assert!(kept.reverse(), "it stays on");
    let TransmitSetting::Offset(offset) = kept.transmit() else {
        return Err("a VFO has an offset".into());
    };
    assert_eq!(
        kept.transmit_frequency()?.as_hz(),
        147_000_000 + offset.as_hz(),
        "on the other side"
    );
    digital.mode = OperatingMode::Dv.try_into()?;
    let _tuned = memory.tune(Band::A, digital.clone())?;
    let (_, kept) = memory.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift(), ShiftDirection::Minus, "band A in DV mode");
    let _tuned = memory.tune(Band::B, digital)?;
    let (_, shifted) = memory.frequency_record(Band::B, frequency(147_000_000)?)?;
    assert_eq!(shifted.mode.mode(), OperatingMode::Dv, "band B in DV mode");
    assert_eq!(shifted.shift(), ShiftDirection::Plus, "has the shift");
    Ok(())
}

/// Every pair was entered with `FQ` with the firmware running in an emulator.
#[test]
fn frequencies_are_rounded_as_the_radio_does() -> TestResult {
    for (step, hz, expected) in [
        (StepSize::Hz5000, 146_524_999, 146_520_000),
        (StepSize::Hz6250, 145_005_499, 145_000_000),
        (StepSize::Hz6250, 145_005_500, 145_006_250),
        (StepSize::Hz12500, 145_011_749, 145_000_000),
        (StepSize::Hz12500, 145_011_750, 145_012_500),
        (StepSize::Hz20000, 223_030_000, 223_020_000),
        (StepSize::Hz25000, 145_024_999, 145_000_000),
        (StepSize::Hz8330, 118_007_659, 118_000_000),
        (StepSize::Hz8330, 118_007_660, 118_008_330),
        (StepSize::Hz8330, 118_015_999, 118_008_330),
        (StepSize::Hz8330, 118_016_000, 118_016_670),
        (StepSize::Hz8330, 118_024_329, 118_016_670),
        (StepSize::Hz8330, 118_024_330, 118_025_000),
    ] {
        let rounded = frequency(hz)?.rounded_to(step);
        assert_eq!(rounded, frequency(expected)?, "{step} {hz}");
    }
    let memory = bench_vfo()?;
    for (band, hz, expected) in [
        (Band::A, 146_521_000, 146_520_000),
        (Band::B, 300_010_000, 300_000_000),
        (Band::B, 223_030_000, 223_020_000),
    ] {
        let (_, record) = memory.frequency_record(band, frequency(hz)?)?;
        assert_eq!(record.receive_frequency.as_hz(), expected, "{band} {hz}");
    }
    assert_eq!(
        memory.frequency_record(Band::B, frequency(135_999_500)?),
        Err(VfoError::OutsideLimits {
            band: Band::B,
            hz: 136_000_000
        }),
        "the next frequency of the raster is in another VFO band"
    );
    Ok(())
}

/// The radio's own sequence on firmware 1.02: selecting 12.5 kHz at 223.020
/// MHz (rounding to 223.0125), then entering 300.000 MHz and 223.020 MHz,
/// tuned 223.0125 MHz with the 12.5 kHz step.
#[test]
fn a_band_b_step_is_remembered_for_its_segment() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let mut selected = memory.vfo(Band::B).clone();
    selected.receive_frequency = frequency(223_012_500)?;
    selected.receive_step = StepSize::Hz12500;
    let _tuned = memory.tune(Band::B, selected)?;
    assert_eq!(
        memory.segment_step(StepSegment::of(frequency(223_020_000)?)),
        Some(StepSize::Hz12500),
        "the segment has the step"
    );
    assert_eq!(
        with(&before, &memory)?.stored(0x5_04E6, 2)?,
        [StepSize::Hz12500.as_raw(), 0],
        "the bytes of the segment"
    );
    let _tuned = memory.tune_frequency(Band::B, frequency(300_000_000)?)?;
    let _tuned = memory.tune_frequency(Band::B, frequency(223_020_000)?)?;
    let record = memory.vfo(Band::B);
    assert_eq!(record.receive_frequency.as_hz(), 223_012_500, "rounded");
    assert_eq!(record.receive_step, StepSize::Hz12500, "the step");

    let mut band_a = memory.vfo(Band::A).clone();
    band_a.receive_step = StepSize::Hz25000;
    let _tuned = memory.tune(Band::A, band_a)?;
    assert_eq!(
        memory.segment_step(StepSegment::of(frequency(145_190_000)?)),
        Some(StepSize::Hz5000),
        "band A keeps no segment steps"
    );
    Ok(())
}

#[test]
fn a_frequency_is_in_the_range_of_one_vfo_band() -> TestResult {
    for (band, hz, vfo) in [
        (Band::A, 135_999_999, Some(VfoBand::A118)),
        (Band::A, 136_000_000, Some(VfoBand::A144)),
        (Band::A, 173_999_999, Some(VfoBand::A144)),
        (Band::A, 174_000_000, None),
        (Band::A, 216_000_000, Some(VfoBand::A220)),
        (Band::A, 410_000_000, Some(VfoBand::A430)),
        (Band::B, 108_000_000, Some(VfoBand::B118)),
        (Band::B, 136_000_000, Some(VfoBand::B144)),
        (Band::B, 215_999_999, Some(VfoBand::BVhf)),
        (Band::B, 216_000_000, Some(VfoBand::B200And300)),
        (Band::B, 469_999_999, Some(VfoBand::B430)),
        (Band::B, 470_000_000, Some(VfoBand::BUhf)),
        (Band::B, 524_000_000, None),
    ] {
        let found = VfoBand::for_frequency(band, frequency(hz)?);
        assert_eq!(found, vfo, "band {band}, {hz} Hz");
    }
    Ok(())
}

#[test]
fn a_band_receives_in_its_vfo_bands() -> TestResult {
    for (band, mhz) in [Band::A, Band::B]
        .into_iter()
        .flat_map(|band| (108..=524).map(move |mhz| (band, mhz)))
    {
        let mut bands = VfoBand::ALL.into_iter().filter(|vfo| vfo.band() == band);
        let is_in_one = bands.any(|vfo| {
            let (lower, end) = vfo.range_mhz();
            (lower..end).contains(&mhz)
        });
        let first = frequency(u32::from(mhz) * 1_000_000)?;
        assert_eq!(band.receives(first), is_in_one, "band {band}, {mhz} MHz");
    }
    Ok(())
}
