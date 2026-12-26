use super::*;
use crate::memory::ChangedPage;
use crate::memory::configuration::fixture::{filled, standard};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Band A's current VFO record in a firmware 1.02 backup.
const CURRENT_A_BYTES: [u8; 40] = [
    0x70, 0x6C, 0xA7, 0x08, 0xC0, 0x27, 0x09, 0x00, 0x22, 0x01, 0x02, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// Band B's current VFO record in the same backup.
const CURRENT_B_BYTES: [u8; 40] = [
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

/// The band B step segment table in the same backup: a step and a mode byte
/// for each of the seventeen segments.
const SEGMENT_BYTES: [u8; 34] = [
    0x06, 0x02, 0x02, 0x00, 0x02, 0x00, 0x02, 0x00, 0x0B, 0x00, 0x06, 0x00, 0x08, 0x00, 0x06, 0x00,
    0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x09, 0x00, 0x06, 0x00,
    0x0B, 0x00,
];

/// The `FO` record each band reported while those records were stored.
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

/// A record with the current band A bytes and `hz` as its receive frequency.
fn record_at(hz: u32) -> [u8; 40] {
    with_frequency(CURRENT_A_BYTES, hz)
}

/// A standard backup of `0x42` holding the bench VFO memory in `profile`.
fn bench(profile: Profile) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0x42)?;
    let base = profile.offset();
    memory.put(base + 0x5_0100, &CURRENT_A_BYTES)?;
    memory.put(base + 0x5_0128, &CURRENT_B_BYTES)?;
    memory.put(base + 0x5_0154, &[1])?;
    memory.put(base + 0x5_0164, &[7])?;
    for (index, (offset, hz)) in OFFSETS.into_iter().zip(BAND_HZ).enumerate() {
        let record = match index {
            1 => CURRENT_A_BYTES,
            3 => A430_BYTES,
            7 => CURRENT_B_BYTES,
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

#[test]
fn vfo_bands_follow_the_stored_layout() -> TestResult {
    for (index, band) in (0_u8..).zip(VfoBand::ALL) {
        assert_eq!(band.index(), index);
        assert_eq!(VfoBand::from_index(index), Some(band));
        let offset = OFFSETS.get(usize::from(index)).ok_or("an offset")?;
        assert_eq!(band.record(Profile::PmOff).start(), 0x5_0200 + offset);
        let limits = 0x5_0488 + 8 * u32::from(index);
        assert_eq!(
            band.limits(Profile::PmOff),
            Region::new(limits, limits + 8)?
        );
        assert_eq!(
            band.record(Profile::Pm1),
            band.record(Profile::PmOff).offset_by(8192)?
        );
        assert_eq!(band.band(), if index < 4 { Band::A } else { Band::B });
    }
    assert_eq!(VfoBand::from_index(10), None);
    assert_eq!(VfoBand::B200And300.to_string(), "B 200 & 300 MHz");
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
        Err(missing(setting))
    );
    let memory = VfoMemory::read(&bench, Profile::Pm3)?;
    memory.store(&mut without_setting)?;
    assert_eq!(memory.store(&mut part(setting)?), Err(missing(vfo)));
    Ok(())
}

#[test]
fn pm_offs_memory_decodes_to_what_fo_reported() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(memory.current(Band::A).cat_record()?.to_wire_fields(), FO_A);
    assert_eq!(memory.current(Band::B).cat_record()?.to_wire_fields(), FO_B);
    assert_eq!(memory.selected(Band::A), VfoBand::A144);
    assert_eq!(memory.selected(Band::B), VfoBand::B200And300);
    assert_eq!(memory.band(VfoBand::A144).record(), memory.current(Band::A));
    assert_eq!(
        memory.band(VfoBand::B200And300).record(),
        memory.current(Band::B)
    );
    for ((band, hz), (lower, end)) in VfoBand::ALL.into_iter().zip(BAND_HZ).zip(LIMITS_MHZ) {
        let stored = memory.band(band);
        assert_eq!(stored.band(), band);
        assert_eq!(stored.record().receive_frequency.as_hz(), hz);
        let limits = stored.limits();
        assert_eq!(
            (
                u32::from(limits.lower_mhz()),
                u32::from(limits.upper_mhz()) + 1
            ),
            (lower, end)
        );
    }
    assert_eq!(with(&before, &memory)?, before);
    Ok(())
}

#[test]
fn tuning_selects_the_vfo_band_and_writes_only_its_records() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let mut record = memory.current(Band::A).clone();
    record.receive_frequency = Frequency::new(446_100_000)?;
    assert_eq!(memory.tune(Band::A, record.clone())?, VfoBand::A430);
    assert_eq!(memory.selected(Band::A), VfoBand::A430);
    assert_eq!(memory.current(Band::A), &record);
    assert_eq!(memory.band(VfoBand::A430).record(), &record);
    let mut expected = before.clone();
    expected.put(0x5_0100, &record.to_bytes())?;
    expected.put(0x5_0154, &[3])?;
    expected.put(0x5_0290, &record.to_bytes())?;
    let after = with(&before, &memory)?;
    assert_eq!(after, expected);
    let pages: Vec<Address> = before
        .replacements(&after)?
        .iter()
        .map(|replacement| replacement.page().address())
        .collect();
    assert_eq!(pages, [Address::new(0x5_0100)?, Address::new(0x5_0200)?]);
    let mut beyond = record;
    beyond.receive_frequency = Frequency::new(523_000_000)?;
    assert_eq!(
        memory.tune(Band::A, beyond),
        Err(VfoError::OutsideLimits {
            band: Band::A,
            hz: 523_000_000
        })
    );
    Ok(())
}

#[test]
fn a_band_record_edit_keeps_the_current_record_in_step() -> TestResult {
    let mut memory = bench_vfo()?;
    let mut unselected = memory.band(VfoBand::B430).record().clone();
    unselected.receive_frequency = Frequency::new(441_000_000)?;
    memory.set_band_record(VfoBand::B430, unselected)?;
    assert_eq!(
        memory.current(Band::B).receive_frequency.as_hz(),
        223_020_000
    );
    let mut selected = memory.current(Band::B).clone();
    selected.receive_frequency = Frequency::new(223_040_000)?;
    memory.set_band_record(VfoBand::B200And300, selected.clone())?;
    assert_eq!(memory.current(Band::B), &selected);
    let mut outside = selected;
    outside.receive_frequency = Frequency::new(146_520_000)?;
    assert!(matches!(
        memory.set_band_record(VfoBand::B200And300, outside),
        Err(VfoError::OutsideLimits { band: Band::B, .. })
    ));
    Ok(())
}

#[test]
fn limits_stay_inside_their_band_and_around_stored_records() -> TestResult {
    assert!(VfoLimits::new(VfoBand::A144, 136, 173).is_ok());
    for (lower, upper) in [(135, 150), (140, 139), (140, 174)] {
        assert_eq!(
            VfoLimits::new(VfoBand::A144, lower, upper),
            Err(VfoError::InvalidLimits {
                band: VfoBand::A144,
                lower_mhz: lower,
                upper_mhz: upper
            })
        );
    }
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.set_limits(VfoBand::A144, 146, 150),
        Err(VfoError::LimitsExcludeRecord {
            band: VfoBand::A144
        })
    );
    memory.set_limits(VfoBand::A144, 144, 147)?;
    let limits = memory.band(VfoBand::A144).limits();
    assert!(limits.contains(Frequency::new(147_995_000)?));
    assert!(!limits.contains(Frequency::new(148_000_000)?));
    let mut expected = before.clone();
    expected.put(0x5_0490, &144_000_000_u32.to_le_bytes())?;
    expected.put(0x5_0494, &148_000_000_u32.to_le_bytes())?;
    assert_eq!(with(&before, &memory)?, expected);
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
        })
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
            })
        );
    }
    Ok(())
}

#[test]
fn another_profile_reads_its_own_memory() -> TestResult {
    let mut before = bench(Profile::Pm2)?;
    before.put(2 * 8192 + 0x5_0100, &record_at(146_520_000))?;
    let mut memory = VfoMemory::read(&before, Profile::Pm2)?;
    assert_eq!(memory.profile(), Profile::Pm2);
    assert_eq!(
        memory.current(Band::A).receive_frequency.as_hz(),
        146_520_000
    );
    assert!(
        VfoMemory::read(&before, Profile::PmOff).is_err(),
        "PM Off holds no records"
    );
    memory.set_limits(VfoBand::BUhf, 500, 523)?;
    let mut expected = before.clone();
    expected.put(2 * 8192 + 0x5_04D0, &500_000_000_u32.to_le_bytes())?;
    assert_eq!(with(&before, &memory)?, expected);
    Ok(())
}

fn frequency(hz: u32) -> Result<Frequency, Box<dyn std::error::Error>> {
    Ok(Frequency::new(hz)?)
}

#[test]
fn band_b_step_segments_follow_the_stored_table() -> TestResult {
    let ranges: Vec<(u16, u16)> = StepSegment::ALL.map(StepSegment::range_mhz).to_vec();
    assert_eq!(ranges.len(), 17);
    assert_eq!(ranges.first(), Some(&(108, 136)));
    assert_eq!(ranges.get(7..13), Some(&[(225, 410); 6][..]));
    assert_eq!(ranges.last(), Some(&(470, 524)));
    let index = |hz| frequency(hz).map(|frequency| StepSegment::of(frequency).index());
    assert_eq!(index(223_020_000)?, 6);
    assert_eq!(index(300_000_000)?, 7);
    assert_eq!(index(Frequency::MAX_HZ)?, 16);
    let [first, .., last] = StepSegment::ALL;
    assert_eq!(first.region(Profile::PmOff).start(), 0x5_04DA);
    assert_eq!(last.region(Profile::Pm1).start(), 0x5_04FA + 8192);
    let memory = bench_vfo()?;
    let steps: Vec<Option<StepSize>> = [0, 6, 7, 14]
        .map(|index| {
            StepSegment::ALL
                .get(index)
                .and_then(|segment| memory.segment_step(*segment))
        })
        .to_vec();
    assert_eq!(
        steps,
        [
            Some(StepSize::Hz12500),
            Some(StepSize::Hz20000),
            Some(StepSize::Hz12500),
            Some(StepSize::Hz25000)
        ]
    );
    assert!(memory.auto_repeater_offset());
    Ok(())
}

/// Each band's current record after `FQ` set the frequency on firmware 1.02,
/// read from the next standard backup, from the bench memory.
#[test]
fn frequency_tuning_reproduces_what_fq_stored() -> TestResult {
    let memory = bench_vfo()?;
    let mut segment_step = with_frequency(CURRENT_B_BYTES, 300_000_000);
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
        assert_eq!(selected, VfoBand::A144);
        assert_eq!(record.shift, shift, "{hz}");
        assert_eq!(record.transmit, memory.current(Band::A).transmit);
        assert_eq!(record.tone_mode, memory.current(Band::A).tone_mode);
    }
    assert_eq!(
        memory.frequency_record(Band::A, frequency(180_000_000)?),
        Err(VfoError::OutsideLimits {
            band: Band::A,
            hz: 180_000_000
        })
    );
    Ok(())
}

#[test]
fn a_frequency_tune_writes_the_bytes_fq_changed() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    assert_eq!(
        memory.tune_frequency(Band::B, frequency(446_000_000)?)?,
        VfoBand::B430
    );
    assert_eq!(memory.selected(Band::B), VfoBand::B430);
    assert_eq!(memory.band(VfoBand::B430).record(), memory.current(Band::B));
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
    assert_eq!(changed, radio);
    Ok(())
}

#[test]
fn the_type_k_offset_plan_applies_only_where_the_radio_applies_it() -> TestResult {
    let shift = |hz| frequency(hz).map(type_k_shift);
    for (hz, expected) in [
        (145_099_999, ShiftDirection::Simplex),
        (145_100_000, ShiftDirection::Minus),
        (145_500_000, ShiftDirection::Simplex),
        (146_000_000, ShiftDirection::Plus),
        (146_400_000, ShiftDirection::Simplex),
        (146_600_000, ShiftDirection::Minus),
        (147_399_999, ShiftDirection::Plus),
        (147_600_000, ShiftDirection::Minus),
        (148_000_000, ShiftDirection::Simplex),
        (223_920_000, ShiftDirection::Minus),
        (225_000_000, ShiftDirection::Simplex),
        (442_000_000, ShiftDirection::Plus),
        (445_000_000, ShiftDirection::Simplex),
        (447_000_000, ShiftDirection::Minus),
        (450_000_000, ShiftDirection::Simplex),
    ] {
        assert_eq!(shift(hz)?, expected, "{hz}");
    }
    let mut stored = bench(Profile::PmOff)?;
    stored.put(0x5_0513, &[0])?;
    let off = VfoMemory::read(&stored, Profile::PmOff)?;
    assert!(!off.auto_repeater_offset());
    let (_, kept) = off.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift, ShiftDirection::Minus);

    let mut memory = bench_vfo()?;
    let mut reversed = memory.current(Band::A).clone();
    reversed.reverse = true;
    assert_eq!(memory.tune(Band::A, reversed)?, VfoBand::A144);
    let (_, kept) = memory.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift, ShiftDirection::Minus);
    let mut digital = memory.current(Band::A).clone();
    digital.reverse = false;
    digital.mode = OperatingMode::Dv.try_into()?;
    assert_eq!(memory.tune(Band::A, digital)?, VfoBand::A144);
    let (_, kept) = memory.frequency_record(Band::A, frequency(147_000_000)?)?;
    assert_eq!(kept.shift, ShiftDirection::Minus);
    Ok(())
}

#[test]
fn frequency_entry_rounds_down_to_the_receive_step() -> TestResult {
    let memory = bench_vfo()?;
    for (band, hz, expected) in [
        (Band::A, 146_521_000, 146_520_000),
        (Band::B, 300_010_000, 300_000_000),
        (Band::B, 223_030_000, 223_020_000),
    ] {
        let (_, record) = memory.frequency_record(band, frequency(hz)?)?;
        assert_eq!(record.receive_frequency.as_hz(), expected, "{band} {hz}");
    }
    Ok(())
}

/// The radio's own sequence on firmware 1.02: selecting 12.5 kHz at 223.020
/// MHz (rounding to 223.0125), then entering 300.000 MHz and 223.020 MHz,
/// tuned 223.0125 MHz with the 12.5 kHz step.
#[test]
fn a_band_b_step_is_remembered_for_its_segment() -> TestResult {
    let before = bench(Profile::PmOff)?;
    let mut memory = VfoMemory::read(&before, Profile::PmOff)?;
    let mut selected = memory.current(Band::B).clone();
    selected.receive_frequency = frequency(223_012_500)?;
    selected.receive_step = StepSize::Hz12500;
    assert_eq!(memory.tune(Band::B, selected)?, VfoBand::B200And300);
    assert_eq!(
        memory.segment_step(StepSegment::of(frequency(223_020_000)?)),
        Some(StepSize::Hz12500)
    );
    assert_eq!(
        with(&before, &memory)?.stored(0x5_04E6, 2)?,
        [StepSize::Hz12500.as_raw(), 0]
    );
    assert_eq!(
        memory.tune_frequency(Band::B, frequency(300_000_000)?)?,
        VfoBand::B200And300
    );
    assert_eq!(
        memory.tune_frequency(Band::B, frequency(223_020_000)?)?,
        VfoBand::B200And300
    );
    let record = memory.current(Band::B);
    assert_eq!(record.receive_frequency.as_hz(), 223_012_500);
    assert_eq!(record.receive_step, StepSize::Hz12500);

    let mut band_a = memory.current(Band::A).clone();
    band_a.receive_step = StepSize::Hz25000;
    assert_eq!(memory.tune(Band::A, band_a)?, VfoBand::A144);
    assert_eq!(
        memory.segment_step(StepSegment::of(frequency(145_190_000)?)),
        Some(StepSize::Hz5000),
        "band A keeps no segment steps"
    );
    Ok(())
}
