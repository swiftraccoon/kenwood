//! Position memory edits planned from backup reports: the pages and the target
//! points they change, the listing, the refusals and the endpoint gate.

use std::fs::File;
use std::path::Path;

use kenwood_tmd750::protocol::mcp::regions::POSITION_MEMORY;
use kenwood_tmd750::types::{Coordinate, LongitudeHemisphere, Region};

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture, fixture_with, write_new};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

fn position(name: &str) -> Result<StoredPosition, TestError> {
    let place = Place::from_degrees(35.6995, 139.770_667)?;
    let mut position = StoredPosition::new(StoredText::new(name)?, place);
    position.set_time_utc(Some(RealTimeClock::new(ClockComponents {
        year: 2026,
        month: 10,
        day: 19,
        hour: 12,
        minute: 34,
        second: 56,
    })?));
    position.set_altitude_meters(Some(40))?;
    position.set_symbol(PositionSymbol::new(b'/', b'-')?);
    Ok(position)
}

/// A backup that holds the position memory with `records` from number 1 on. The
/// last one is the target point of PM1.
fn backup(directory: &Path, records: &[StoredPosition]) -> Result<PathBuf, TestError> {
    let document = fixture_with("position_memory", &POSITION_MEMORY)?;
    changed_backup(directory, document, |memory| {
        let mut positions = PositionMemory::default();
        let mut last = None;
        for record in records {
            last = Some(positions.add(record.clone())?);
        }
        positions.set_target(Profile::Pm1, last)?;
        positions.store(memory)?;
        Ok(())
    })
}

fn edit(backup: PathBuf, remove: &[u8], add: &[[&str; 3]], target: &[[&str; 2]]) -> EditRequest {
    let words = |words: &[&str]| words.iter().map(|&word| word.to_owned()).collect();
    EditRequest {
        backup,
        remove: remove.to_vec(),
        add: words(add.as_flattened()),
        altitude: None,
        symbol: "\\K".to_owned(),
        target: words(target.as_flattened()),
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
fn an_add_writes_the_first_record_and_the_index() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), &[])?;
    let snapshot = Snapshot::load(&report)?;
    let add = [["HOME", "35.6995", "-139.770667"]];
    let mut request = edit(report, &[], &add, &[]);
    let prepared = request.prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x4_C000, 0x4_CF00]);
    let first = PositionNumber::new(1)?;
    let added = prepared.after.get(first).ok_or("position 1")?;
    assert_eq!(added.name().to_string(), "HOME");
    let place = added.place().ok_or("a place")?;
    assert_eq!(place.latitude.coordinate(), Coordinate::new(35, 41, 9700)?);
    assert_eq!(place.longitude.hemisphere(), LongitudeHemisphere::West);
    assert_eq!(
        place.longitude.coordinate(),
        Coordinate::new(139, 46, 2400)?
    );
    assert_eq!(added.altitude_meters(), None);
    assert_eq!(added.symbol(), Some(PositionSymbol::PROGRAM_DEFAULT));
    assert!(added.time_utc().is_some());

    request.altitude = Some(-2);
    request.symbol = "/-".to_owned();
    let prepared = request.prepare(&snapshot)?;
    let added = prepared.after.get(first).ok_or("position 1")?;
    assert_eq!(added.altitude_meters(), Some(-2));
    assert_eq!(added.symbol(), Some(PositionSymbol::new(b'/', b'-')?));
    Ok(())
}

#[test]
fn a_removed_position_leaves_its_number_free_and_is_no_target() -> TestResult {
    let directory = tempfile::tempdir()?;
    let positions = [position("HOME")?, position("WORK")?];
    let report = backup(directory.path(), &positions)?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report.clone(), &[1], &[], &[]).prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x4_CF00]);
    let description = description(&prepared);
    let changed = |pointer: &str| {
        let change = description.get("position_memory");
        change.and_then(|change| change.pointer(pointer)).cloned()
    };
    assert_eq!(changed("/before/1/number"), Some(json!(2)));
    assert_eq!(changed("/after/0/number"), Some(json!(2)));
    assert_eq!(changed("/after/0/name"), Some(json!("WORK")));
    assert_eq!(changed("/after/1"), None);
    assert_eq!(changed("/targets_before/1"), Some(json!(2)));
    assert_eq!(changed("/targets_after/1"), Some(json!(2)));

    let prepared = edit(report.clone(), &[2], &[], &[]).prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x4_CF00, 0x5_2001]);
    assert_eq!(prepared.after.target(Profile::Pm1), None);

    let add = [["NEW", "1", "2"]];
    let target = [["pm-off", "1"], ["pm1", "none"]];
    let prepared = edit(report, &[1], &add, &target).prepare(&snapshot)?;
    let expected = [
        "  1. \"NEW\", 1.000000 2.000000, symbol \\K, ",
        "  2. \"WORK\", 35.699500 139.770667, altitude 40 m, symbol /-, 2026-10-19 12:34:56 UTC.",
        "Target point of PM Off: 1.",
    ];
    let lines = lines(&prepared.after);
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, expected) in lines.iter().zip(expected) {
        assert!(line.starts_with(expected), "{line}");
    }
    Ok(())
}

#[test]
fn a_position_without_most_fields_and_an_unreadable_one_are_listed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), &[position("HOME")?, position("WORK")?])?;
    let mut memory = Snapshot::load(&report)?.configuration().clone();
    let mut record = [0xFF; 32];
    // A name, and a time, a place, an altitude and a symbol that are none.
    record[..16].copy_from_slice(b"STATION\0\0\0\0\0\0\0\0\x10");
    record[24..28].copy_from_slice(&1_000_001_i32.to_le_bytes());
    memory
        .bytes_mut(Region::new(0x4_C000, 0x4_C020)?)?
        .copy_from_slice(&record);
    memory
        .bytes_mut(Region::new(0x4_C020, 0x4_C022)?)?
        .copy_from_slice(b"\0X");
    let lines = lines(&PositionMemory::read(&memory)?);
    let [first, second, target] = lines.as_slice() else {
        return Err(format!("three lines, not {lines:?}").into());
    };
    assert_eq!(first, "  1. \"STATION\".");
    assert!(second.starts_with("  2. cannot be read: "), "{second}");
    assert_eq!(target, "Target point of PM1: 2.");
    Ok(())
}

#[test]
fn an_edit_needs_a_position_memory_backup_and_valid_fields() -> TestResult {
    let directory = tempfile::tempdir()?;
    let standard = directory.path().join("standard.json");
    write_new(&standard, &fixture())?;
    let without = Snapshot::load(&standard)?;
    let refused = edit(standard, &[1], &[], &[]).prepare(&without);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--position-memory")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );

    let report = backup(directory.path(), &[position("HOME")?, position("WORK")?])?;
    let snapshot = Snapshot::load(&report)?;
    let add = |fields: [&str; 3]| edit(report.clone(), &[], &[fields], &[]);
    let target = |fields: [&str; 2]| edit(report.clone(), &[], &[], &[fields]);
    let cases = [
        (edit(report.clone(), &[], &[], &[]), "give at least one"),
        (edit(report.clone(), &[3], &[], &[]), "holds no position 3"),
        (edit(report.clone(), &[0], &[], &[]), "1 to 100, not 0"),
        (add(["HOME", "abc", "0"]), "not a number of degrees"),
        (add(["HOME", "91", "0"]), "91 is not from -90 to 90"),
        (add(["HOME", "0", "NaN"]), "NaN is not from -180 to 180"),
        (add(["ABCDEFGHIJ", "0", "0"]), "at most 9 bytes"),
        (target(["pm6", "1"]), "PM Off and PM1 to PM5"),
        (target(["pm1", "x"]), "neither the number"),
        (target(["pm1", "3"]), "no stored position 3"),
    ];
    for (request, expected) in cases {
        let result = request.prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    let mut symbol = add(["HOME", "0", "0"]);
    symbol.symbol = "/".to_owned();
    let result = symbol.prepare(&snapshot);
    assert!(
        matches!(&result, Err(error) if error.to_string().contains("table byte then a code byte")),
        "{:?}",
        result.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn a_report_missing_a_position_page_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), &[])?;
    let mut document: Value = serde_json::from_reader(File::open(&report)?)?;
    let _last = document
        .pointer_mut("/backup/position_memory")
        .and_then(Value::as_array_mut)
        .ok_or("position memory segments")?
        .pop();
    let truncated = directory.path().join("truncated.json");
    write_new(&truncated, &document)?;
    let result = Snapshot::load(&truncated);
    assert!(
        matches!(&result, Err(error) if error.to_string().contains("position memory pages")),
        "{:?}",
        result.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "position",
            "apply",
            "--backup",
            "report.json",
            "--add",
            "HOME",
            "-33.8688",
            "151.2093",
            "--altitude",
            "-2",
            "--target",
            "pm1",
            "1",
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
    let request = crate::mcp::parse(&arguments(&["--apply"]))?;
    let refused = request.validate_endpoint_selection(false);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--port")),
        "{refused:?}"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
