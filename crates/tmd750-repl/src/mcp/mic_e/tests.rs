//! Mic-E type code edits planned from backup reports: the entry and page
//! they change, the refusals, the journal description and the endpoint gate.

use std::path::Path;

use kenwood_tmd750::types::Region;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A backup whose tables are empty except Kenwood handheld entry 1, which
/// holds `*` named `TM-D750`.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        let mut tables = MicETypeCodeTables::default();
        let entry = MicETypeCode::new('*', "TM-D750")?;
        tables.set(MicEFamily::KenwoodHandheld, 0, entry)?;
        tables.store(memory)?;
        Ok(())
    })
}

fn edit(
    backup: PathBuf,
    family: Family,
    position: usize,
    entry: Option<(char, &str)>,
) -> EditRequest {
    EditRequest {
        backup,
        family,
        position,
        code: entry.map(|(code, _)| code),
        model: entry.map(|(_, model)| model.to_owned()),
        clear: entry.is_none(),
    }
}

/// The entry before and after a change, in words.
fn change(prepared: &Prepared) -> [String; 2] {
    [&prepared.before, &prepared.after]
        .map(|tables| show(tables, prepared.family, prepared.position))
}

#[test]
fn an_edit_stores_one_entry_and_plans_the_tables_page() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Family::Yaesu, 3, Some(('_', "FT-99"))).prepare(&snapshot)?;
    let new = MicETypeCode::new('_', "FT-99")?.to_string();
    assert_eq!(change(&prepared), ["unused", &new]);
    let replacement = prepared.replacement.as_ref().ok_or("one changed page")?;
    assert_eq!(replacement.page().address().as_u32(), 0x800);
    assert_eq!(
        description(&prepared).get("mic_e"),
        Some(&json!({
            "family": "yaesu",
            "position": 3,
            "before": null,
            "after": {"code": "_", "model": "FT-99"},
        }))
    );
    Ok(())
}

#[test]
fn an_entry_that_cannot_be_read_is_shown_and_can_be_replaced() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = changed_backup(directory.path(), fixture(), |memory| {
        MicETypeCodeTables::default().store(memory)?;
        let entry = Region::new(0x860, 0x862)?;
        memory.bytes_mut(entry)?.copy_from_slice(b" X");
        Ok(())
    })?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Family::KenwoodMobile, 2, Some(('*', "X"))).prepare(&snapshot)?;
    let [before, after] = change(&prepared);
    assert!(before.starts_with("cannot be read: "), "{before}");
    assert_eq!(after, MicETypeCode::new('*', "X")?.to_string());
    let other = show(&prepared.before, MicEFamily::KenwoodMobile, 0);
    assert_eq!(other, "unused", "the reason belongs to one entry");
    Ok(())
}

#[test]
fn an_edit_needs_an_entry_or_clear_and_a_listed_position() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let mut incomplete = edit(report.clone(), Family::Yaesu, 1, None);
    incomplete.clear = false;
    let cases = [
        (incomplete, "give --code"),
        (edit(report.clone(), Family::Yaesu, 0, None), "position 0"),
        (edit(report.clone(), Family::Yaesu, 6, None), "position 6"),
        (
            edit(report.clone(), Family::Yaesu, 1, Some((' ', "X"))),
            "printable ASCII",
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
    let cleared = edit(report.clone(), Family::KenwoodHandheld, 1, None).prepare(&snapshot)?;
    let old = MicETypeCode::new('*', "TM-D750")?.to_string();
    assert_eq!(change(&cleared), [&old, "unused"]);
    assert!(cleared.replacement.is_some());
    let unchanged = edit(report, Family::KenwoodMobile, 2, None).prepare(&snapshot)?;
    assert!(unchanged.replacement.is_none());
    Ok(())
}

#[test]
fn apply_requires_apply_an_explicit_port_and_one_kind_of_edit() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "mic-e",
            "apply",
            "--backup",
            "report.json",
            "--family",
            "kenwood-mobile",
            "--position",
            "2",
            "--code",
            "*",
            "--model",
            "TM-D750",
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
        crate::mcp::parse(&arguments(&["--apply", "--clear"])).is_err(),
        "--clear conflicts with --code"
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
