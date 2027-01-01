//! VFO memory edits planned from backup reports: tuning, limits, the pages
//! and journal description they produce, the refusals and the endpoint gate.

use std::collections::BTreeMap;
use std::path::Path;

use kenwood_tmd750::types::{ShiftDirection, StepSize};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Band A's current VFO record in a firmware 1.02 backup: 145.190 MHz FM,
/// minus 600 kHz.
const CURRENT_A: [u8; 40] = [
    0x70, 0x6C, 0xA7, 0x08, 0xC0, 0x27, 0x09, 0x00, 0x22, 0x01, 0x02, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// Band B's: 223.020 MHz FM simplex.
const CURRENT_B: [u8; 40] = [
    0xE0, 0x03, 0x4B, 0x0D, 0x00, 0x6A, 0x18, 0x00, 0x88, 0x01, 0x00, 0x08, 0x08, 0x00, 0x00, 0x43,
    0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x44,
    0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
];

/// Each VFO band record's offset from `0x50200` and receive frequency.
const BANDS: [(u32, u32); 10] = [
    (0, 118_000_000),
    (48, 145_190_000),
    (96, 223_000_000),
    (144, 446_000_000),
    (256, 118_000_000),
    (304, 144_000_000),
    (352, 180_750_000),
    (400, 223_020_000),
    (448, 440_000_000),
    (512, 523_000_000),
];

/// The stored limit pairs: lower bound and end, in megahertz.
const LIMITS: [(u32, u32); 10] = [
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

/// The band B step segment table of the same backup: a step and a mode byte
/// per segment.
const SEGMENTS: [u8; 34] = [
    0x06, 0x02, 0x02, 0x00, 0x02, 0x00, 0x02, 0x00, 0x0B, 0x00, 0x06, 0x00, 0x08, 0x00, 0x06, 0x00,
    0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x06, 0x00, 0x09, 0x00, 0x06, 0x00,
    0x0B, 0x00,
];

fn put(patches: &mut BTreeMap<u32, u8>, address: u32, bytes: &[u8]) {
    for (offset, byte) in (address..).zip(bytes) {
        let _previous = patches.insert(offset, *byte);
    }
}

/// A backup with PM Off in use, which holds the VFO memory of [`vfo_patches`].
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    crate::mcp::snapshot::tests::patched_backup(directory, &vfo_patches())
}

/// The image bytes that put PM Off in use and hold its VFO memory: both bands
/// in VFO mode, band A at 145.190 MHz FM and band B at 223.020 MHz FM.
pub(crate) fn vfo_patches() -> BTreeMap<u32, u8> {
    let mut patches = BTreeMap::from([(10, 0), (0x4_F009, 0)]);
    put(&mut patches, 0x5_0100, &CURRENT_A);
    put(&mut patches, 0x5_0128, &CURRENT_B);
    // The memory channel, the CALL flag, the tuning mode and the VFO band.
    put(&mut patches, 0x5_0150, &[21, 0, 0, 0, 1]);
    put(&mut patches, 0x5_0160, &[0, 0, 0, 0, 7]);
    for (index, (offset, hz)) in BANDS.into_iter().enumerate() {
        let record = match index {
            1 => CURRENT_A,
            7 => CURRENT_B,
            _ => {
                let mut record = CURRENT_A;
                for (destination, source) in record.iter_mut().zip(hz.to_le_bytes()) {
                    *destination = source;
                }
                record
            }
        };
        put(&mut patches, 0x5_0200 + offset, &record);
        put(&mut patches, 0x5_0228 + offset, &[0xFF; 8]);
    }
    for (index, (lower, end)) in (0_u32..).zip(LIMITS) {
        put(
            &mut patches,
            0x5_0488 + 8 * index,
            &(lower * 1_000_000).to_le_bytes(),
        );
        put(
            &mut patches,
            0x5_048C + 8 * index,
            &(end * 1_000_000).to_le_bytes(),
        );
    }
    put(&mut patches, 0x5_04DA, &SEGMENTS);
    put(&mut patches, 0x5_0513, &[1]);
    patches
}

fn edit(backup: PathBuf, tune: Option<[&str; 2]>, limits: Option<[&str; 3]>) -> EditRequest {
    let owned = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    EditRequest {
        backup,
        profile: None,
        tune: tune.map(|words| owned(&words)),
        vfo_mode: false,
        limits: limits.map(|words| owned(&words)),
    }
}

fn pages(prepared: &Prepared) -> Vec<u32> {
    prepared
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect()
}

#[test]
fn a_tune_inside_the_selected_vfo_band_plans_its_two_records() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Some(["b", "223.040"]), None).prepare(&snapshot)?;
    assert_eq!(prepared.change, Change::Tune(Band::B, VfoBand::B200And300));
    assert_eq!(pages(&prepared), [0x5_0100, 0x5_0300]);
    assert_eq!(
        description(&prepared).get("vfo"),
        Some(&json!({
            "slot": 0,
            "change": {"tune": {
                "band": "b",
                "vfo_band": "b200-300",
                "before_hz": 223_020_000,
                "after_hz": 223_040_000,
                "before_tuning_mode": "vfo",
                "after_tuning_mode": "vfo",
            }},
        }))
    );
    assert_eq!(mode_notice(&prepared, Band::B), None, "it is in VFO mode");
    Ok(())
}

/// Band A is on memory channel 021, a copy of which is its record in use.
#[test]
fn a_band_on_a_channel_stays_there_unless_vfo_mode_is_asked_for() -> TestResult {
    let mut patches = vfo_patches();
    put(&mut patches, 0x5_0100, &CURRENT_B);
    put(&mut patches, 0x5_0153, &[1]);
    let directory = tempfile::tempdir()?;
    let report = crate::mcp::snapshot::tests::patched_backup(directory.path(), &patches)?;
    let snapshot = Snapshot::load(&report)?;
    let memory = VfoMemory::read(snapshot.configuration(), Profile::PmOff)?;
    assert_eq!(
        band_line(&memory, Band::A),
        "PM Off band A: Memory 021, 223.020000 MHz FM. \
         VFO: 145.190000 MHz FM, VFO band A 144 MHz."
    );

    let mut request = edit(report, Some(["a", "145.200"]), None);
    let prepared = request.prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x5_0200], "only the VFO band");
    let notice = mode_notice(&prepared, Band::A).ok_or("a notice")?;
    assert!(notice.contains("Memory mode"), "{notice}");
    request.vfo_mode = true;
    let prepared = request.prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x5_0100, 0x5_0200], "the mode, too");
    let notice = mode_notice(&prepared, Band::A).ok_or("a notice")?;
    assert!(notice.contains("from Memory to VFO mode"), "{notice}");
    assert_eq!(
        description(&prepared)
            .get("vfo")
            .and_then(|vfo| vfo.pointer("/change/tune")),
        Some(&json!({
            "band": "a",
            "vfo_band": "a144",
            "before_hz": 145_190_000,
            "after_hz": 145_200_000,
            "before_tuning_mode": "memory",
            "after_tuning_mode": "vfo",
        }))
    );
    Ok(())
}

#[test]
fn an_edit_means_the_profile_in_use_unless_it_names_another() -> TestResult {
    let mut patches = vfo_patches();
    let offset = Profile::Pm2.offset();
    let of_pm2: Vec<_> = patches
        .range(0x5_0000..)
        .map(|(address, byte)| (address + offset, *byte))
        .collect();
    patches.extend(of_pm2);
    patches.extend([(0x4_F009, 2)]);
    let directory = tempfile::tempdir()?;
    let report = crate::mcp::snapshot::tests::patched_backup(directory.path(), &patches)?;
    let snapshot = Snapshot::load(&report)?;
    let mut request = edit(report, Some(["b", "223.040"]), None);
    assert_eq!(pages(&request.prepare(&snapshot)?), [0x5_4100, 0x5_4300]);
    request.profile = Some(Profile::PmOff);
    assert_eq!(pages(&request.prepare(&snapshot)?), [0x5_0100, 0x5_0300]);
    Ok(())
}

#[test]
fn a_tune_into_another_vfo_band_selects_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Some(["a", "446.100"]), None).prepare(&snapshot)?;
    assert_eq!(prepared.change, Change::Tune(Band::A, VfoBand::A430));
    assert_eq!(prepared.after.selected(Band::A), VfoBand::A430);
    assert_eq!(pages(&prepared), [0x5_0100, 0x5_0200]);
    Ok(())
}

#[test]
fn the_listing_shows_auto_offset_and_each_band_b_step_range_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let memory = VfoMemory::read(snapshot.configuration(), Profile::PmOff)?;
    let lines = list_lines(&memory);
    assert_eq!(
        lines.first().map(String::as_str),
        Some("PM Off band A: 145.190000 MHz FM, VFO band A 144 MHz.")
    );
    assert!(
        lines.contains(&"Auto Repeater Offset: on.".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(
            &"Band B steps and modes: 108-136 MHz 12.5 kHz AM, 136-144 MHz 5 kHz FM, \
              144-148 MHz 5 kHz FM, 148-174 MHz 5 kHz FM, 174-216 MHz 50 kHz FM, \
              216-220 MHz 12.5 kHz FM, 220-225 MHz 20 kHz FM, 225-410 MHz 12.5 kHz FM, \
              410-420 MHz 12.5 kHz FM, 420-450 MHz 25 kHz FM, 450-470 MHz 12.5 kHz FM, \
              470-524 MHz 50 kHz FM."
                .to_owned()
        ),
        "{lines:?}"
    );
    Ok(())
}

#[test]
fn a_tune_takes_the_step_and_shift_the_radio_takes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let segment = edit(report.clone(), Some(["b", "300.000"]), None).prepare(&snapshot)?;
    let record = segment.after.vfo(Band::B);
    assert_eq!(
        [record.receive_step, record.transmit_step],
        [StepSize::Hz12500, StepSize::Hz20000]
    );
    let repeater = edit(report, Some(["a", "147.000"]), None).prepare(&snapshot)?;
    assert_eq!(repeater.after.vfo(Band::A).shift(), ShiftDirection::Plus);
    Ok(())
}

#[test]
fn a_limits_edit_writes_the_limits_page() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, None, Some(["b200-300", "222", "224"])).prepare(&snapshot)?;
    assert_eq!(prepared.change, Change::Limits(VfoBand::B200And300));
    assert_eq!(pages(&prepared), [0x5_0400]);
    assert_eq!(
        description(&prepared).get("vfo"),
        Some(&json!({
            "slot": 0,
            "change": {"limits": {
                "vfo_band": "b200-300",
                "before_mhz": [216, 409],
                "after_mhz": [222, 224],
            }},
        }))
    );
    Ok(())
}

#[test]
fn an_edit_needs_one_valid_change() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let cases = [
        (edit(report.clone(), None, None), "give --tune"),
        (
            edit(report.clone(), Some(["c", "146.520"]), None),
            "band must be a or b",
        ),
        (
            edit(report.clone(), Some(["a", "180.000"]), None),
            "no VFO band of band A",
        ),
        (
            edit(report.clone(), None, Some(["b-xyz", "1", "2"])),
            "VFO band must be one of",
        ),
        (
            edit(report.clone(), None, Some(["a144", "146", "150"])),
            "leave out",
        ),
        (
            edit(report, None, Some(["a144", "136", "low"])),
            "whole number of megahertz",
        ),
    ];
    for (request, expected) in cases {
        let result = request.prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    Ok(())
}

#[test]
fn every_vfo_band_name_parses_back_to_its_band() -> TestResult {
    for band in VfoBand::ALL {
        assert_eq!(parse_vfo_band(label(band))?, band);
    }
    Ok(())
}

#[test]
fn set_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "vfo",
            "set",
            "--backup",
            "report.json",
            "--tune",
            "b",
            "223.040",
        ]
        .iter()
        .chain(extra)
        .map(|word| (*word).to_owned())
        .collect::<Vec<_>>()
    };
    assert!(
        crate::mcp::parse(&arguments(&[])).is_err(),
        "--apply is required"
    );
    assert!(
        crate::mcp::parse(&arguments(&["--apply", "--limits", "a144", "136", "173"])).is_err(),
        "--tune conflicts with --limits"
    );
    let _tune = crate::mcp::parse(&arguments(&["--apply", "--vfo-mode"]))?;
    let request = crate::mcp::parse(&arguments(&["--apply"]))?;
    let refused = request.validate_endpoint_selection(false);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--port")),
        "{refused:?}"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
