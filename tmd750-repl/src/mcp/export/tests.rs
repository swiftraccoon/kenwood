//! Offline exports from a backup report: the `.d750` file, its header and
//! normalized bytes, the fill and the startup-screen input; the callsign and
//! hotspot list files; and the gate.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

use kenwood_tmd750::RadioConfig;
use kenwood_tmd750::file::{
    FILE_SIZE_FULL, FILE_SIZE_WITHOUT_STARTUP_SCREEN, FileLayout, HEADER_SIZE, parse_callsign_list,
    parse_hotspot_list,
};
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::callsign_list::{
    CALLSIGN_LIST_ENDS_ADDRESS, CallsignEntry, CallsignList,
};
use kenwood_tmd750::memory::repeater_list::RepeaterSlot;
use kenwood_tmd750::memory::restore::RestorePlan;
use kenwood_tmd750::types::{IMAGE_LENGTH, StoredCallsign};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// The fixture backup written as `report.json` in `directory`.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    let path = directory.join("report.json");
    serde_json::to_writer(
        File::create_new(&path)?,
        &crate::mcp::snapshot::tests::fixture(),
    )?;
    Ok(path)
}

/// `mcp export d750` with `extra` arguments.
fn parse(extra: &[&str]) -> Result<ExportRequest, TestError> {
    let arguments: Vec<String> = ["mcp", "export", "d750"]
        .iter()
        .chain(extra)
        .map(|word| (*word).to_owned())
        .collect();
    match crate::mcp::parse(&arguments)? {
        crate::mcp::McpCommand::Export(request) => Ok(request),
        other => Err(format!("parsed {other:?}").into()),
    }
}

#[test]
fn export_writes_the_full_file_with_the_official_header_and_normalized_prefix() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup(directory.path())?;
    let out = directory.path().join("export.d750");
    let request = parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &out.to_string_lossy(),
    ])?;
    run(&request)?;
    let config = RadioConfig::from_bytes(&std::fs::read(&out)?)?;
    assert_eq!(config.header().radio_type_bytes(), *b"K21");
    let image = config.image_bytes();
    assert_eq!(image.len(), IMAGE_LENGTH);
    assert_eq!(
        image.get(..8),
        Some([0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF].as_slice()),
        "byte 0 is the image type code and bytes 1 to 7 are 0xFF"
    );
    assert_eq!(image.get(8).copied(), Some(0x42), "fixture pages hold 0x42");
    assert_eq!(
        image.get(48).copied(),
        Some(0xFF),
        "the default fill is erased"
    );
    assert_eq!(image.get(393_216).copied(), Some(0xFF));
    assert!(
        run(&request).is_err(),
        "an existing file is never overwritten"
    );
    Ok(())
}

#[test]
fn export_takes_a_zero_fill_and_a_startup_screen_capture() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup(directory.path())?;
    let screen = directory.path().join("bitmap.bin");
    std::fs::write(&screen, vec![0x5A; 1_536_000])?;
    let out = directory.path().join("export.d750");
    let request = parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &out.to_string_lossy(),
        "--fill",
        "zero",
        "--startup-screen",
        &screen.to_string_lossy(),
    ])?;
    run(&request)?;
    let config = RadioConfig::from_bytes(&std::fs::read(&out)?)?;
    let image = config.image_bytes();
    assert_eq!(image.get(48).copied(), Some(0x00), "zero fill");
    assert_eq!(
        image.get(393_216).copied(),
        Some(0x5A),
        "startup-screen bytes are placed at the area's start"
    );
    assert_eq!(image.get(1_929_215).copied(), Some(0x5A), "and at its end");
    assert_eq!(
        image.get(1_929_216).copied(),
        Some(0x00),
        "the final page after the area is filled"
    );
    let short = directory.path().join("short.bin");
    std::fs::write(&short, vec![0x5A; 1_535_999])?;
    let refused_out = directory.path().join("refused.d750");
    let request = parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &refused_out.to_string_lossy(),
        "--startup-screen",
        &short.to_string_lossy(),
    ])?;
    let refused = run(&request);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("1536000")),
        "{refused:?}"
    );
    assert!(
        !refused_out.exists(),
        "nothing is written when the startup-screen input has the wrong length"
    );
    Ok(())
}

/// The header the radio's Menu 800 wrote on firmware 1.02, type `K,2,1`.
fn radio_header() -> [u8; HEADER_SIZE] {
    let mut header = [0xFF; HEADER_SIZE];
    for (offset, bytes) in [
        (0, b"TM-D750".as_slice()),
        (8, b"V1.02".as_slice()),
        (16, b"TM-D750".as_slice()),
        (32, b"\0".as_slice()),
        (128, b"K21".as_slice()),
    ] {
        for (byte, value) in header.iter_mut().skip(offset).zip(bytes) {
            *byte = *value;
        }
    }
    header
}

#[test]
fn the_radio_layout_writes_the_radios_short_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup(directory.path())?;
    let out = directory.path().join("radio.d750");
    let request = parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &out.to_string_lossy(),
        "--layout",
        "radio",
    ])?;
    run(&request)?;
    let bytes = std::fs::read(&out)?;
    assert_eq!(bytes.len(), 393_472, "the header and image bytes 0..393216");
    assert_eq!(
        bytes.get(..HEADER_SIZE),
        Some(radio_header().as_slice()),
        "the radio's header, with the firmware version at offset 8"
    );
    let image = bytes.get(HEADER_SIZE..).ok_or("the image")?;
    assert_eq!(
        image.get(..8),
        Some([0xFF; 8].as_slice()),
        "bytes 0 to 5 are 0xFF and the unread bytes 6 and 7 hold the erased fill"
    );
    assert_eq!(image.get(8).copied(), Some(0x42), "fixture pages hold 0x42");
    assert_eq!(image.get(48).copied(), Some(0xFF), "the default fill");
    assert!(
        run(&request).is_err(),
        "an existing file is never overwritten"
    );
    let zero = directory.path().join("zero.d750");
    run(&parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &zero.to_string_lossy(),
        "--layout",
        "radio",
        "--fill",
        "zero",
    ])?)?;
    let zero = std::fs::read(&zero)?;
    assert_eq!(
        zero.get(HEADER_SIZE..HEADER_SIZE + 8),
        Some([0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00].as_slice()),
        "bytes 0 to 5 are 0xFF whatever the fill; bytes 6 and 7 are unread"
    );
    assert_eq!(zero.get(HEADER_SIZE + 48).copied(), Some(0x00));
    Ok(())
}

#[test]
fn both_layouts_round_trip_and_restore_nothing() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup(directory.path())?;
    let snapshot = Snapshot::load(&backup)?;
    let default = directory.path().join("default.d750");
    run(&parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &default.to_string_lossy(),
    ])?)?;
    for (layout, file_layout, length) in [
        ("program", FileLayout::Full, FILE_SIZE_FULL),
        (
            "radio",
            FileLayout::WithoutStartupScreen,
            FILE_SIZE_WITHOUT_STARTUP_SCREEN,
        ),
    ] {
        let out = directory.path().join(format!("{layout}.d750"));
        run(&parse(&[
            "--backup",
            &backup.to_string_lossy(),
            "--out",
            &out.to_string_lossy(),
            "--layout",
            layout,
        ])?)?;
        let bytes = std::fs::read(&out)?;
        assert_eq!(bytes.len(), length, "the {layout} file's length");
        let parsed = crate::mcp::restore::read_d750(&out)?;
        assert_eq!(parsed.layout(), file_layout);
        assert_eq!(
            parsed.to_bytes(),
            bytes,
            "the {layout} file parses back byte for byte"
        );
        assert_eq!(
            RestorePlan::from_d750(snapshot.configuration(), &parsed)?.replacements(),
            [],
            "restoring the {layout} file onto its own backup changes no page"
        );
    }
    assert_eq!(
        std::fs::read(&default)?,
        std::fs::read(directory.path().join("program.d750"))?,
        "the program layout is the default"
    );
    Ok(())
}

#[test]
fn the_radio_layout_refuses_a_startup_screen_capture() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup(directory.path())?;
    let screen = directory.path().join("bitmap.bin");
    std::fs::write(&screen, vec![0x5A; 1_536_000])?;
    let out = directory.path().join("radio.d750");
    let refused = run(&parse(&[
        "--backup",
        &backup.to_string_lossy(),
        "--out",
        &out.to_string_lossy(),
        "--layout",
        "radio",
        "--startup-screen",
        &screen.to_string_lossy(),
    ])?);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--layout program")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    assert!(!out.exists(), "nothing is written");
    assert!(
        parse(&["--backup", "a.json", "--out", "b.d750", "--layout", "card"]).is_err(),
        "the layouts are program and radio"
    );
    Ok(())
}

#[test]
fn export_is_offline_and_needs_no_port() -> TestResult {
    for layout in ["program", "radio"] {
        let request = crate::mcp::parse(
            &[
                "mcp", "export", "d750", "--backup", "a.json", "--out", "b.d750", "--layout",
                layout,
            ]
            .map(str::to_owned),
        )?;
        request.validate_endpoint_selection(false)?;
        assert!(
            crate::mcp::run_offline(&request).is_some(),
            "the {layout} export runs from files alone"
        );
    }
    for command in ["callsign-list", "hotspot-list"] {
        let request = crate::mcp::parse(
            &[
                "mcp", "export", command, "--backup", "a.json", "--out", "b.tsv",
            ]
            .map(str::to_owned),
        )?;
        request.validate_endpoint_selection(false)?;
        assert!(
            crate::mcp::run_offline(&request).is_some(),
            "{command} runs from files alone"
        );
    }
    Ok(())
}

/// A slot of the hotspot list that holds no record.
const UNUSED: &str = "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffffffff0000000000000000fbffffffffffffffffff00f0ffffffff";
/// Akihabara, JP1YLA A, stored with no previous or next record.
const AKIHABARA: &str = "416b6968616261726100000000000000546f6b796f00000000000000000000004a5031594c4120414a5031594c4120478032e319404b4c002329e4258b2e6009f3015c02ffff0000000000eeffffffff";

fn hex(text: &str) -> Result<Vec<u8>, TestError> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            let digits = text.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

/// `mcp export COMMAND --backup BACKUP --out OUT`.
fn parse_list(command: &str, backup: &Path, out: &Path) -> Result<ExportRequest, TestError> {
    let (backup, out) = (backup.to_string_lossy(), out.to_string_lossy());
    let arguments: Vec<String> = [
        "mcp", "export", command, "--backup", &*backup, "--out", &*out,
    ]
    .iter()
    .map(|word| (*word).to_owned())
    .collect();
    match crate::mcp::parse(&arguments)? {
        crate::mcp::McpCommand::Export(request) => Ok(request),
        other => Err(format!("parsed {other:?}").into()),
    }
}

/// `patches` storing `bytes` from `address`.
fn place(patches: &mut BTreeMap<u32, u8>, address: u32, bytes: &[u8]) {
    for (offset, byte) in (address..).zip(bytes) {
        let _previous = patches.insert(offset, *byte);
    }
}

/// Patches storing `entries` as the callsign list, compact from slot 0.
fn callsign_patches(entries: Vec<CallsignEntry>) -> Result<BTreeMap<u32, u8>, TestError> {
    let stored = CallsignList::from_entries(entries)?;
    let mut patches = BTreeMap::new();
    for (slot, entry) in &stored {
        place(&mut patches, slot.address(), &entry.to_bytes());
    }
    let ends: Vec<u8> = match (stored.iter().next(), stored.iter().next_back()) {
        (Some((head, _)), Some((tail, _))) => [head.index(), tail.index()]
            .iter()
            .flat_map(|slot| slot.to_le_bytes())
            .collect(),
        _ => vec![0xFF; 4],
    };
    place(&mut patches, CALLSIGN_LIST_ENDS_ADDRESS, &ends);
    Ok(patches)
}

/// Patches storing `record` alone in hotspot slot 0, or no record, with the
/// voice codes of its country and group.
fn hotspot_patches(record: Option<&str>) -> Result<BTreeMap<u32, u8>, TestError> {
    let kind = RepeaterListKind::Hotspot;
    let mut patches = BTreeMap::new();
    for index in 0..kind.capacity() {
        place(
            &mut patches,
            RepeaterSlot::new(kind, index)?.address(),
            &hex(UNUSED)?,
        );
    }
    let ends = match record {
        Some(record) => {
            place(
                &mut patches,
                RepeaterSlot::new(kind, 0)?.address(),
                &hex(record)?,
            );
            [0, 0, 0, 0]
        }
        None => [0xFF; 4],
    };
    place(&mut patches, kind.ends_address(), &ends);
    place(&mut patches, REPEATER_COUNTRY_VOICE_ADDRESS, b"JPN\0");
    place(&mut patches, REPEATER_GROUP_VOICE_ADDRESS, b"JA1\0");
    Ok(patches)
}

#[test]
fn callsign_list_export_writes_the_radios_file_and_never_overwrites() -> TestResult {
    let directory = tempfile::tempdir()?;
    let empty = tempfile::tempdir()?;
    let backup =
        crate::mcp::snapshot::tests::patched_backup(empty.path(), &callsign_patches(Vec::new())?)?;
    let out = directory.path().join("empty.tsv");
    let request = parse_list("callsign-list", &backup, &out)?;
    run(&request)?;
    assert_eq!(
        std::fs::read(&out)?,
        write_callsign_list(&CallsignList::new())?,
        "an empty list is the header line alone"
    );
    assert!(
        run(&request).is_err(),
        "an existing file is never overwritten"
    );
    let entry = CallsignEntry::new(
        StoredText::new("REF001 C")?,
        StoredCallsign::new("REF001CL")?,
        StoredText::new("Link reflector 1 C")?,
    )?;
    let one = tempfile::tempdir()?;
    let backup = crate::mcp::snapshot::tests::patched_backup(
        one.path(),
        &callsign_patches(vec![entry.clone()])?,
    )?;
    let out = directory.path().join("one.tsv");
    run(&parse_list("callsign-list", &backup, &out)?)?;
    let written = std::fs::read(&out)?;
    assert_eq!(
        parse_callsign_list(&written)?,
        CallsignList::from_entries(vec![entry])?,
        "the file holds the backup's entry"
    );
    Ok(())
}

#[test]
fn hotspot_list_export_writes_the_radios_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let empty = tempfile::tempdir()?;
    let backup =
        crate::mcp::snapshot::tests::patched_backup(empty.path(), &hotspot_patches(None)?)?;
    let out = directory.path().join("empty.tsv");
    run(&parse_list("hotspot-list", &backup, &out)?)?;
    assert_eq!(
        std::fs::read(&out)?,
        write_hotspot_list(&[])?,
        "an empty list is the header line alone"
    );
    let one = tempfile::tempdir()?;
    let backup = crate::mcp::snapshot::tests::patched_backup(
        one.path(),
        &hotspot_patches(Some(AKIHABARA))?,
    )?;
    let out = directory.path().join("one.tsv");
    run(&parse_list("hotspot-list", &backup, &out)?)?;
    let rows = parse_hotspot_list(&std::fs::read(&out)?)?;
    let row = rows.first().ok_or("one row")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(row.callsign().text(), "JP1YLA A");
    assert_eq!(
        (row.country_voice().as_str(), row.group_voice().as_str()),
        ("JPN", "JA1"),
        "Aux 1 and Aux 2 hold the record's country and group voice codes"
    );
    Ok(())
}

#[test]
fn a_hotspot_record_without_a_row_writes_no_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut unobserved = hex(AKIHABARA)?;
    *unobserved.get_mut(74).ok_or("byte 74")? = 1;
    let mut patches = hotspot_patches(Some(AKIHABARA))?;
    place(
        &mut patches,
        RepeaterSlot::new(RepeaterListKind::Hotspot, 0)?.address(),
        &unobserved,
    );
    let backup = crate::mcp::snapshot::tests::patched_backup(directory.path(), &patches)?;
    let out = directory.path().join("refused.tsv");
    let refused = run(&parse_list("hotspot-list", &backup, &out)?);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("record byte 74")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    assert!(!out.exists(), "nothing is written for a refused record");
    Ok(())
}
