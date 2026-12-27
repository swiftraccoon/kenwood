//! Changes of the repeater and hotspot lists planned from backup reports: the
//! lines of a list, a changed, an added and a removed record with the pages
//! that they write and their journal description, the refusals and the endpoint
//! gate.

use std::path::Path;

use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, RegionIndex, RepeaterFrequency, RepeaterOffset,
};
use kenwood_tmd750::types::Region;
use serde_json::{Value, json};

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Akihabara, JP1YLA A, as the radio stores it.
const AKIHABARA: &str = "416b6968616261726100000000000000546f6b796f00000000000000000000004a5031594c4120414a5031594c4120478032e319404b4c002329e4258b2e6009f3015c02ffff0000000000eeffff0100";

fn akihabara() -> Result<RepeaterRecord, TestError> {
    let bytes: Vec<u8> = (0..AKIHABARA.len())
        .step_by(2)
        .map(|index| {
            let digits = AKIHABARA.get(index..index + 2).ok_or("two digits")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect::<Result<_, TestError>>()?;
    let bytes = bytes.try_into().map_err(|_| "a record's length")?;
    Ok(RepeaterRecord::from_bytes(bytes)?.ok_or("a record")?)
}

/// A backup whose repeater list holds `record` alone in slot 0 and whose
/// hotspot list is empty. It names a world region, a country and two groups.
fn backup_of(directory: &Path, record: RepeaterRecord) -> Result<Snapshot, TestError> {
    let report = changed_backup(directory, fixture(), |memory| {
        RepeaterList::from_records(RepeaterListKind::Repeater, vec![record])?.store(memory)?;
        RepeaterList::new(RepeaterListKind::Hotspot).store(memory)?;
        let mut names = RepeaterNames::new();
        names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
        names.set_country(CountryIndex::new(0)?, StoredText::new("Japan")?);
        names.set_group(GroupIndex::new(0)?, StoredText::new("JA1 : Kanto")?);
        names.set_group(GroupIndex::new(1)?, StoredText::new("JA2 : Tokai")?);
        names.store(memory)?;
        Ok(())
    })?;
    Snapshot::load(&report)
}

/// The backup of Akihabara.
fn backup(directory: &Path) -> Result<Snapshot, TestError> {
    backup_of(directory, akihabara()?)
}

/// The change of `mcp repeater preview` with these options.
fn edit(options: &[&str]) -> Result<EditRequest, TestError> {
    let arguments = ["mcp", "repeater", "preview", "--backup", "report.json"];
    let arguments: Vec<String> = arguments
        .iter()
        .chain(options)
        .map(|word| (*word).to_owned())
        .collect();
    match crate::mcp::parse(&arguments)? {
        crate::mcp::McpCommand::Repeater(RepeaterRequest {
            command: RepeaterCommand::Preview(edit),
        }) => Ok(edit),
        other => Err(format!("parsed {other:?}").into()),
    }
}

/// The addresses of the pages that a change writes.
fn pages(prepared: &Prepared) -> Vec<u32> {
    prepared
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect()
}

/// A record in the words of `mcp repeater list`.
fn words(record: Option<&RepeaterRecord>) -> Option<String> {
    record.map(summary)
}

#[test]
fn an_edit_plans_one_page_changing_only_its_fields() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    let request = edit(&["--slot", "0", "--frequency", "434.330", "--name", "Akiba"])?;
    let prepared = request.prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x2_A000]);
    let replacement = prepared.replacements.first().ok_or("one changed page")?;
    let changed: Vec<usize> = replacement
        .expected()
        .iter()
        .zip(replacement.replacement())
        .enumerate()
        .filter(|(_, (old, new))| old != new)
        .map(|(offset, _)| offset)
        .collect();
    assert_eq!(changed, [3, 5, 6, 7, 8, 48, 49]);
    assert_eq!(
        words(prepared.before.as_ref()).as_deref(),
        Some(
            "Akihabara / Tokyo  JP1YLA A via JP1YLA G  434.320000 MHz +5.000000 MHz  \
             Digital  35.69950,139.77067  UTC+09:00"
        )
    );
    assert_eq!(
        words(prepared.after.as_ref()).as_deref(),
        Some(
            "Akiba / Tokyo  JP1YLA A via JP1YLA G  434.330000 MHz +5.000000 MHz  \
             Digital  35.69950,139.77067  UTC+09:00"
        )
    );
    Ok(())
}

#[test]
fn every_field_can_be_changed_and_the_journal_has_them() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    let request = edit(&[
        "--slot",
        "0",
        "--callsign",
        "N0CALL B",
        "--gateway",
        "",
        "--frequency",
        "53.0",
        "--offset",
        "0.5",
        "--shift",
        "off",
        "--mode",
        "nfm",
        "--lockout",
        "on",
        "--name",
        "-Test-",
        "--sub-name",
        "",
        "--group",
        "JA2 : Tokai",
    ])?;
    let prepared = request.prepare(&snapshot)?;
    let journal = description(&prepared);
    assert_eq!(
        journal.get("repeater"),
        Some(&json!({
            "list": "repeater",
            "slot": 0,
            "before": {
                "name": "Akihabara",
                "sub_name": "Tokyo",
                "callsign": "JP1YLA A",
                "gateway": "JP1YLA G",
                "frequency_hz": 434_320_000,
                "offset_hz": 5_000_000,
                "shift": "plus",
                "mode": "dv",
                "locked_out": false,
                "region": 0,
                "country": 0,
                "group": 0,
            },
            "after": {
                "name": "-Test-",
                "sub_name": "",
                "callsign": "N0CALL B",
                "gateway": null,
                "frequency_hz": 53_000_000,
                "offset_hz": 500_000,
                "shift": "off",
                "mode": "nfm",
                "locked_out": true,
                "region": 0,
                "country": 0,
                "group": 1,
            },
        }))
    );
    assert_eq!(
        words(prepared.after.as_ref()).as_deref(),
        Some(
            "-Test-  N0CALL B  53.000000 MHz  FM-N  35.69950,139.77067  UTC+09:00  \
             locked out"
        )
    );
    Ok(())
}

#[test]
fn a_frequency_and_an_offset_change_together() -> TestResult {
    let mut record = akihabara()?;
    record.set_frequency(RepeaterFrequency::from_mhz_str("1291.5")?)?;
    record.set_offset(RepeaterOffset::from_mhz_str("80")?)?;
    let directory = tempfile::tempdir()?;
    let snapshot = backup_of(directory.path(), record)?;
    // Below 500 MHz the radio takes no offset of 80 MHz.
    let down = ["--slot", "0", "--frequency", "434.32", "--offset", "5"];
    let after = edit(&down)?.prepare(&snapshot)?.after;
    assert_eq!(after, Some(akihabara()?));
    let alone = edit(&["--slot", "0", "--frequency", "434.32"])?.prepare(&snapshot);
    assert!(
        matches!(&alone, Err(error) if error.to_string().contains("is above")),
        "{:?}",
        alone.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn an_edit_to_what_the_backup_holds_plans_no_page() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    for options in [
        &["--slot", "0", "--frequency", "434.320"][..],
        &["--slot", "0"][..],
    ] {
        let prepared = edit(options)?.prepare(&snapshot)?;
        assert_eq!(prepared.after, prepared.before, "{options:?}");
        assert!(prepared.replacements.is_empty(), "{options:?}");
    }
    Ok(())
}

#[test]
fn a_record_is_added_at_the_end_and_one_is_removed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    let request = edit(&[
        "--add",
        "--callsign",
        "N0CALL C",
        "--frequency",
        "145.67",
        "--region",
        "Asia",
        "--country",
        "Japan",
        "--group",
        "JA2 : Tokai",
    ])?;
    let added = request.prepare(&snapshot)?;
    assert_eq!((added.slot.index(), added.before.as_ref()), (1, None));
    assert_eq!(
        words(added.after.as_ref()).as_deref(),
        Some("N0CALL C  145.670000 MHz  Digital  UTC+00:00")
    );
    assert_eq!(
        pages(&added),
        [0x2_A000, 0x4_9300],
        "both records are in the first page, the last page has the ends of the list"
    );
    let journal = description(&added);
    let change = journal.get("repeater").ok_or("repeater description")?;
    assert_eq!(change.get("before"), Some(&Value::Null));

    let hotspot = edit(&[
        "--hotspots",
        "--add",
        "--callsign",
        "N0CALL B",
        "--frequency",
        "433.6125",
    ])?;
    let hotspot = hotspot.prepare(&snapshot)?;
    assert_eq!(hotspot.slot.kind(), RepeaterListKind::Hotspot);
    assert_eq!(pages(&hotspot), [0x4_9400, 0x4_9D00]);

    let removed = edit(&["--remove", "0"])?.prepare(&snapshot)?;
    assert_eq!((removed.slot.index(), removed.after.as_ref()), (0, None));
    assert_eq!(pages(&removed), [0x2_A000, 0x4_9300]);
    Ok(())
}

#[test]
fn the_list_shows_each_record_with_its_place_and_names_a_damaged_one() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    let mut memory = snapshot.configuration().clone();
    let names = RepeaterNames::read(&memory)?;
    let list = RepeaterList::read(&memory, RepeaterListKind::Repeater)?;
    assert_eq!(
        lines(&list, &names),
        [
            "   0  Akihabara / Tokyo  JP1YLA A via JP1YLA G  434.320000 MHz +5.000000 MHz  \
          Digital  35.69950,139.77067  UTC+09:00  [Asia / Japan / JA1 : Kanto]"
        ]
    );
    memory
        .bytes_mut(Region::new(0x2_A000 + 74, 0x2_A000 + 75)?)?
        .fill(3);
    let list = RepeaterList::read(&memory, RepeaterListKind::Repeater)?;
    assert_eq!(
        lines(&list, &names),
        ["Damaged: repeater slot 0: the mode has the unknown value 3."]
    );
    Ok(())
}

#[test]
fn a_change_needs_a_stored_record_a_whole_new_one_and_storable_values() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = backup(directory.path())?;
    for (options, expected) in [
        (&["--slot", "1"][..], "slot 1 holds no record"),
        (
            &["--hotspots", "--slot", "0"][..],
            "hotspot slot 0 holds no record",
        ),
        (&["--remove", "1"][..], "slot 1 holds no record"),
        (&["--slot", "1500"][..], "outside"),
        (
            &["--slot", "0", "--offset", "99"][..],
            "the offset 99.000000 MHz is above",
        ),
        (
            &["--slot", "0", "--group", "JA3 : Kinki"][..],
            r#"no group has the name "JA3 : Kinki""#,
        ),
        (
            &["--add", "--frequency", "145.67"][..],
            "needs --callsign and --frequency",
        ),
        (
            &["--add", "--callsign", "N0CALL C", "--frequency", "145.67"][..],
            "needs --region, --country and --group",
        ),
    ] {
        let result = edit(options)?.prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    for (options, expected) in [
        (&[][..], "--slot"),
        (&["--slot", "0", "--add"][..], "cannot be used with"),
        (
            &["--remove", "0", "--name", "Gone"][..],
            "cannot be used with",
        ),
        (
            &["--slot", "0", "--name", "\u{6771}\u{4eac}"][..],
            "no stored form",
        ),
        (
            &["--slot", "0", "--frequency", "434.33 MHz"][..],
            "megahertz",
        ),
        (&["--slot", "0", "--callsign", "n0call"][..], "--callsign"),
    ] {
        let result = edit(options);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    Ok(())
}

#[test]
fn set_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "repeater",
            "set",
            "--backup",
            "report.json",
            "--slot",
            "0",
            "--frequency",
            "434.330",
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
    let list = crate::mcp::parse(
        &["mcp", "repeater", "list", "--backup", "report.json"].map(str::to_owned),
    )?;
    list.validate_endpoint_selection(false)?;
    Ok(())
}
