//! Offline exports from a backup report: the `.d750` file, its header and
//! normalized bytes, the fill and the startup-screen input; the files of the
//! three lists; the start-up picture; and the gate.

use std::collections::BTreeMap;
use std::path::Path;

use kenwood_tmd750::StartupPicture;
use kenwood_tmd750::file::D750Header;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, REPEATER_RECORD_SIZE, RegionIndex, RepeaterList, RepeaterNames,
    RepeaterRecord, VoiceCode,
};
use kenwood_tmd750::memory::restore::{OperatingModes, RestorePlan};
use kenwood_tmd750::protocol::mcp::regions::card_import;
use kenwood_tmd750::types::{DstarCallsign, IMAGE_LENGTH};

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture, patched_backup, write_new};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// The fixture backup written as `report.json` in `directory`.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    let path = directory.join("report.json");
    write_new(&path, &fixture())?;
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
    let file = D750File::from_bytes(&std::fs::read(&out)?)?;
    assert_eq!(
        file.header().as_bytes().get(128..131),
        Some(b"K21".as_slice()),
        "the radio's type"
    );
    let image = file.image_bytes();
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
    let file = D750File::from_bytes(&std::fs::read(&out)?)?;
    let image = file.image_bytes();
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

/// A backup that holds pictures: red in PM Off, blue in PM5 and black in the
/// other profiles. PM5 is in use.
fn backup_with_pictures(directory: &Path) -> Result<PathBuf, TestError> {
    crate::mcp::startup_picture::tests::backup(
        directory,
        Profile::Pm5,
        &[],
        &[(Profile::PmOff, [0x00, 0xF8]), (Profile::Pm5, [0x1F, 0x00])],
    )
}

#[test]
fn export_places_the_pictures_of_a_backup() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup_with_pictures(directory.path())?
        .display()
        .to_string();
    let screen = directory.path().join("bitmap.bin");
    std::fs::write(&screen, vec![0x5A; 1_536_000])?;
    let screen = screen.display().to_string();
    let export = |name: &str, extra: &[&str]| -> Result<Vec<u8>, TestError> {
        let out = directory.path().join(name);
        let path = out.display().to_string();
        run(&parse(
            &[&["--backup", &backup, "--out", &path], extra].concat(),
        )?)?;
        let file = D750File::from_bytes(&std::fs::read(&out)?)?;
        Ok(file.image_bytes().to_vec())
    };
    let program = export("program.d750", &[])?;
    for (start, bytes, place) in [
        (
            393_214,
            [0xFF, 0xFF, 0x00, 0xF8],
            "the first picture's start",
        ),
        (546_814, [0x00, 0xF8, 0xFF, 0xFF], "its end"),
        (
            649_214,
            [0xFF, 0xFF, 0x00, 0x00],
            "the second picture's start",
        ),
        (
            1_826_814,
            [0x1F, 0x00, 0xFF, 0xFF],
            "the last picture's end",
        ),
    ] {
        let held = program.get(start..start + 4);
        assert_eq!(held, Some(bytes.as_slice()), "{place}");
    }
    let radio = export("radio.d750", &["--layout", "radio"])?;
    assert_eq!(radio.len(), 393_216, "the pictures are left out");
    assert_eq!(radio.get(8..), program.get(8..393_216));
    let replaced = export("replaced.d750", &["--startup-screen", &screen])?;
    let area = replaced.get(393_216..1_929_216).ok_or("the area")?;
    assert!(area.iter().all(|byte| *byte == 0x5A), "the file is used");
    Ok(())
}

#[test]
fn startup_picture_export_writes_a_bmp_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = backup_with_pictures(directory.path())?
        .display()
        .to_string();
    let export = |backup: &str, name: &str, extra: &[&str]| -> Result<Vec<u8>, TestError> {
        let out = directory.path().join(name);
        let path = out.display().to_string();
        let words = ["mcp", "export", "startup-picture", "--backup", backup];
        let words = [words.as_slice(), &["--out", &path], extra].concat();
        let words: Vec<String> = words.into_iter().map(str::to_owned).collect();
        let crate::mcp::McpCommand::Export(request) = crate::mcp::parse(&words)? else {
            return Err("an export".into());
        };
        run(&request)?;
        Ok(std::fs::read(out)?)
    };
    for (name, extra, color) in [
        ("in-use.bmp", &[][..], [0, 0, 0xFF]),
        ("off.bmp", &["--profile", "PM Off"], [0xFF, 0, 0]),
    ] {
        let picture = StartupPicture::from_bmp(&export(&backup, name, extra)?)?;
        let pixels = picture.to_rgb();
        assert!(pixels.as_chunks().0.iter().all(|pixel| *pixel == color));
    }
    let again = export(&backup, "off.bmp", &[]);
    assert!(
        matches!(&again, Err(error) if error.to_string().contains("a file with this name already")),
        "an existing file is never overwritten: {again:?}"
    );
    let standard = directory.path().join("standard");
    std::fs::create_dir(&standard)?;
    let layout = BTreeMap::from([(10, 0), (0x4_F009, 0)]);
    let standard = patched_backup(&standard, &layout)?;
    let without = export(&standard.display().to_string(), "none.bmp", &[]);
    assert!(
        matches!(&without, Err(error) if error.to_string().contains("--startup-pictures")),
        "{without:?}"
    );
    assert!(!directory.path().join("none.bmp").exists());
    Ok(())
}

/// The header the radio's Menu 800 wrote on firmware 1.02, type `K,2,1`.
fn radio_header() -> [u8; D750Header::SIZE] {
    let mut header = [0xFF; D750Header::SIZE];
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
    let (header, image) = bytes
        .split_first_chunk::<{ D750Header::SIZE }>()
        .ok_or("a header")?;
    assert_eq!(
        header,
        &radio_header(),
        "the radio's header, with the firmware version at offset 8"
    );
    let first = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF];
    assert_eq!(
        image.get(..8),
        Some(first.as_slice()),
        "bytes 0 to 5 are 0xFF, and bytes 6 and 7 are those of a radio that starts as usual"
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
    let zero = D750File::from_bytes(&std::fs::read(&zero)?)?;
    assert_eq!(
        zero.image_bytes().get(..8),
        Some(first.as_slice()),
        "the fill does not change the first bytes"
    );
    assert_eq!(
        zero.image_bytes().get(48).copied(),
        Some(0x00),
        "the zero fill"
    );
    Ok(())
}

#[test]
fn an_export_says_what_an_import_at_the_radio_would_erase() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let standard = snapshot.configuration();
    let warning = import_warning(standard).ok_or("a standard backup lacks lists")?;
    for list in [
        "Menu 810",
        "the position memory",
        "the paired Bluetooth devices",
        "the Wi-Fi networks",
    ] {
        assert!(warning.contains(list), "{warning}");
    }
    let pages = card_import().into_iter().flat_map(Region::pages);
    let pages = pages.map(|page| (page, vec![0; page.len()]));
    let whole = Configuration::from_pages(standard.identity().clone(), pages)?;
    assert_eq!(import_warning(&whole), None, "nothing is missing");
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
        ("program", D750Layout::Program, 1_929_728),
        ("radio", D750Layout::Radio, 393_472),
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
        let parsed = D750File::from_bytes(&bytes)?;
        assert_eq!(parsed.layout(), file_layout, "the {layout} file's layout");
        assert!(
            parsed.to_bytes() == bytes,
            "the {layout} file parses back byte for byte"
        );
        let saved = crate::mcp::restore::read_d750(&out)?;
        let current = snapshot.configuration();
        let plan = RestorePlan::new(current, &saved, &[], OperatingModes::Restore)?;
        assert_eq!(
            plan.replacements(),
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
    for command in ["repeater-list", "callsign-list", "hotspot-list"] {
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

/// Akihabara, JP1YLA A, stored with no previous or next record.
const AKIHABARA: &str = "416b6968616261726100000000000000546f6b796f00000000000000000000004a5031594c4120414a5031594c4120478032e319404b4c002329e4258b2e6009f3015c02ffff0000000000eeffffffff";

/// The bytes of [`AKIHABARA`].
fn akihabara() -> Result<[u8; REPEATER_RECORD_SIZE], TestError> {
    let bytes = (0..AKIHABARA.len()).step_by(2).map(|index| {
        let digits = AKIHABARA.get(index..index + 2).ok_or("two digits")?;
        Ok(u8::from_str_radix(digits, 16)?)
    });
    let bytes = bytes.collect::<Result<Vec<u8>, TestError>>()?;
    Ok(bytes.try_into().map_err(|_| "a record's length")?)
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

/// A backup whose callsign list holds `entries`.
fn callsign_backup(directory: &Path, entries: Vec<CallsignEntry>) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        CallsignList::from_entries(entries)?.store(memory)?;
        Ok(())
    })
}

/// A backup whose list of `kind` holds `record` alone, or no record, with the
/// names and voice codes of the record's world region, country and group.
fn list_backup(
    directory: &Path,
    kind: RepeaterListKind,
    record: Option<[u8; REPEATER_RECORD_SIZE]>,
) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        let record = record
            .map(RepeaterRecord::from_bytes)
            .transpose()?
            .flatten();
        RepeaterList::from_records(kind, Vec::from_iter(record))?.store(memory)?;
        for region in RepeaterNames::regions() {
            memory.bytes_mut(region)?.fill(0);
        }
        let mut names = RepeaterNames::read(memory)?;
        let (japan, kanto) = (CountryIndex::new(0)?, GroupIndex::new(0)?);
        names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
        names.set_country(japan, StoredText::new("Japan")?);
        names.set_country_voice(japan, VoiceCode::new("JPN")?);
        names.set_group(kanto, StoredText::new("JA1 : Kanto")?);
        names.set_group_voice(kanto, VoiceCode::new("JA1")?);
        names.store(memory)?;
        Ok(())
    })
}

/// The text of a list file: UTF-16 behind a byte-order mark.
fn list_text(path: &Path) -> Result<String, TestError> {
    let file = std::fs::read(path)?;
    let units = file.as_chunks().0.iter().copied().map(u16::from_le_bytes);
    let text = char::decode_utf16(units).collect::<Result<String, _>>()?;
    let text = text.strip_prefix('\u{feff}').ok_or("a byte-order mark")?;
    Ok(text.to_owned())
}

#[test]
fn callsign_list_export_writes_the_radios_file_and_never_overwrites() -> TestResult {
    let directory = tempfile::tempdir()?;
    let empty = tempfile::tempdir()?;
    let backup = callsign_backup(empty.path(), Vec::new())?;
    let out = directory.path().join("empty.tsv");
    let request = parse_list("callsign-list", &backup, &out)?;
    run(&request)?;
    assert_eq!(
        list_text(&out)?,
        "Name\tCallsign\tMemo\r\n",
        "an empty list is the header line alone"
    );
    assert!(
        run(&request).is_err(),
        "an existing file is never overwritten"
    );
    let entry = CallsignEntry::new(
        StoredText::new("REF001 C")?,
        DstarCallsign::new("REF001CL")?,
        StoredText::new("Link reflector 1 C")?,
    );
    let one = tempfile::tempdir()?;
    let backup = callsign_backup(one.path(), vec![entry])?;
    let out = directory.path().join("one.tsv");
    run(&parse_list("callsign-list", &backup, &out)?)?;
    assert_eq!(
        list_text(&out)?,
        "Name\tCallsign\tMemo\r\nREF001 C\tREF001CL\tLink reflector 1 C\r\n",
        "the file holds the backup's entry"
    );
    Ok(())
}

#[test]
fn repeater_list_export_writes_the_radios_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let kind = RepeaterListKind::Repeater;
    let backup = list_backup(directory.path(), kind, Some(akihabara()?))?;
    let out = directory.path().join("repeaters.tsv");
    let request = parse_list("repeater-list", &backup, &out)?;
    run(&request)?;
    let text = list_text(&out)?;
    let (_header, rows) = text.split_once("\r\n").ok_or("a header line")?;
    assert_eq!(
        rows,
        "1\tAsia\t1\tJapan\t1\tJA1 : Kanto\tJP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t\
         434.32\t+\t5\tDigital\tOff\tOff\tApprox.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\t\
         On\tOn\tOn\tJPN\tJA1\t\r\n",
        "the row of the record, with the names of its places"
    );
    assert!(
        run(&request).is_err(),
        "an existing file is never overwritten"
    );
    Ok(())
}

#[test]
fn hotspot_list_export_writes_the_radios_file() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let directory = tempfile::tempdir()?;
    let empty = tempfile::tempdir()?;
    let backup = list_backup(empty.path(), kind, None)?;
    let out = directory.path().join("empty.tsv");
    run(&parse_list("hotspot-list", &backup, &out)?)?;
    let header = "Callsign\tGateway\tLockout\tName\tSub Name\tFrequency\tShift\tOffset\tMode\t\
                  Uplink Tone\tDownlink Tone\tPosition\tLat DD\tLat MM.mm\tN/S\tLon DDD\t\
                  Lon MM.mm\tE/W\tTime Zone\tAux 1\tAux 2\tAux 3\r\n";
    assert_eq!(
        list_text(&out)?,
        header,
        "an empty list is the header line alone"
    );
    let one = tempfile::tempdir()?;
    let backup = list_backup(one.path(), kind, Some(akihabara()?))?;
    let out = directory.path().join("one.tsv");
    run(&parse_list("hotspot-list", &backup, &out)?)?;
    let row = "JP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t434.32\t+\t5\tDigital\tOff\tOff\t\
               Approx.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\t\t\t\r\n";
    assert_eq!(
        list_text(&out)?,
        format!("{header}{row}"),
        "the row of the record; a hotspot has no voice codes"
    );
    Ok(())
}

#[test]
fn a_repeater_without_a_place_writes_no_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut record = akihabara()?;
    record[70..74].fill(0xFF);
    let kind = RepeaterListKind::Repeater;
    let backup = list_backup(directory.path(), kind, Some(record))?;
    let out = directory.path().join("refused.tsv");
    let refused = run(&parse_list("repeater-list", &backup, &out)?);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("repeater slot 0")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    assert!(!out.exists(), "nothing is written for a refused record");
    Ok(())
}
