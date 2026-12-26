//! Callsign-list edits planned from backup reports: positions, appended
//! entries, the pages they change, the journal description and the endpoint
//! gate.

use std::path::Path;

use kenwood_tmd750::types::Region;
use serde_json::Value;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

fn entry(name: &str, callsign: &str, memo: &str) -> Result<CallsignEntry, TestError> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        DstarCallsign::new(callsign)?,
        StoredText::new(memo)?,
    ))
}

/// A backup whose callsign list holds `entries`.
fn backup(directory: &Path, entries: &[CallsignEntry]) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        CallsignList::from_entries(entries.to_vec())?.store(memory)?;
        Ok(())
    })
}

fn edit(backup: PathBuf, remove: &[usize], add: &[&str]) -> EditRequest {
    EditRequest {
        backup,
        remove: remove.to_vec(),
        add: add.iter().map(|word| (*word).to_owned()).collect(),
    }
}

#[test]
fn an_edit_removes_by_position_and_adds_at_the_end() -> TestResult {
    let directory = tempfile::tempdir()?;
    let stored = [
        entry("Alpha", "W1AW", "first")?,
        entry("Bravo", "K1ABC", "")?,
        entry("Charlie", "N0CALL", "third")?,
    ];
    let report = backup(directory.path(), &stored)?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(
        report,
        &[2],
        &["Delta", "DL1ABC", "Jürgen", "REF001 C", "REF001CL", ""],
    )
    .prepare(&snapshot)?;
    assert_eq!(
        lines(&prepared.after),
        [
            r#"  1. "Alpha" "W1AW" memo "first" (slot 0)."#,
            r#"  2. "Charlie" "N0CALL" memo "third" (slot 2)."#,
            r#"  3. "Delta" "DL1ABC" memo "Jürgen" (slot 1)."#,
            r#"  4. "REF001 C" "REF001CL" memo "" (slot 3)."#,
        ],
        "an entry that stays keeps its slot"
    );
    let pages: Vec<u32> = prepared
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x2_5000, 0x4_9300]);
    let journal = description(&prepared);
    assert_eq!(
        journal
            .get("callsign_list")
            .and_then(|list| list.pointer("/before/1/name")),
        Some(&Value::from("Bravo"))
    );
    assert_eq!(
        journal
            .get("callsign_list")
            .and_then(|list| list.pointer("/after/2/memo")),
        Some(&Value::from("Jürgen"))
    );
    Ok(())
}

#[test]
fn an_edit_needs_listed_positions_valid_entries_and_room() -> TestResult {
    let directory = tempfile::tempdir()?;
    let stored = [entry("Alpha", "W1AW", "")?, entry("Bravo", "K1ABC", "")?];
    let report = backup(directory.path(), &stored)?;
    let snapshot = Snapshot::load(&report)?;
    for (remove, add, expected) in [
        (&[][..], &[][..], "give at least one"),
        (&[0][..], &[][..], "position 0"),
        (&[3][..], &[][..], "position 3"),
        (&[1, 1][..], &[][..], "more than once"),
        (&[][..], &["Seventeen bytes!!", "W1AW", ""][..], "16 bytes"),
        (&[][..], &["Name", "TOOLONGCALL", ""][..], "TOOLONGCALL"),
        (&[1][..], &["Name", "K1ABC", ""][..], "slot 1 already"),
    ] {
        let result = edit(report.clone(), remove, add).prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    let unchanged = edit(report, &[2], &["Bravo", "K1ABC", ""]).prepare(&snapshot)?;
    assert!(
        unchanged.replacements.is_empty(),
        "re-adding the removed last entry stores the same list"
    );
    Ok(())
}

#[test]
fn a_damaged_entry_is_named_and_the_others_are_listed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = changed_backup(directory.path(), fixture(), |memory| {
        let entries = vec![entry("Alpha", "W1AW", "")?, entry("Bravo", "K1ABC", "")?];
        CallsignList::from_entries(entries)?.store(memory)?;
        let callsign = Region::new(0x2_5010, 0x2_5018)?;
        memory.bytes_mut(callsign)?.copy_from_slice(b"w1aw\0\0\0\0");
        Ok(())
    })?;
    let snapshot = Snapshot::load(&report)?;
    let lines = lines(&CallsignList::read(snapshot.configuration())?);
    let [bravo, damaged] = lines.as_slice() else {
        return Err(format!("two lines, not {lines:?}").into());
    };
    assert_eq!(bravo, r#"  1. "Bravo" "K1ABC" memo "" (slot 1)."#);
    let expected = "Damaged: callsign list slot 0: the callsign ";
    assert!(damaged.starts_with(expected), "{damaged}");
    Ok(())
}

#[test]
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "callsign-list",
            "apply",
            "--backup",
            "report.json",
            "--add",
            "CQ",
            "CQCQCQ",
            "",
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
