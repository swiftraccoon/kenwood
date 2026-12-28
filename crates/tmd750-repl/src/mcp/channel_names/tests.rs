//! Channel names planned from backup reports: argument checks, the pages a
//! set of names changes, the journal description and the endpoint gate.

use std::path::Path;

use kenwood_tmd750::types::Region;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A backup without a name for any channel.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        memory.bytes_mut(Region::new(0x1_0000, 0x1_44E0)?)?.fill(0);
        Ok(())
    })
}

fn selection(backup: PathBuf, set: &[&str], clear: &[&str]) -> NamesSelection {
    NamesSelection {
        backup,
        set: set.iter().map(|word| (*word).to_owned()).collect(),
        clear: clear.iter().map(|word| (*word).to_owned()).collect(),
    }
}

#[test]
fn names_plan_each_changed_page_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let mut set = vec!["995", "Batch 995", "996", "Batch 996", "l05", "Lower 5"];
    set.extend(["wx3", "Zürich", "uhf-dv", "Calling"]);
    let prepared = selection(report, &set, &["000"]).prepare(&snapshot)?;
    let pages: Vec<u32> = prepared
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(
        pages,
        [0x1_3E00, 0x1_3F00, 0x1_4500, 0x1_4700],
        "995 and 996 share a page; channel 0 is already unnamed"
    );
    assert_eq!(
        description(&prepared).get("channel_names"),
        Some(&json!([
            {"channel": "995", "name": "Batch 995"},
            {"channel": "996", "name": "Batch 996"},
            {"channel": "L05", "name": "Lower 5"},
            {"channel": "wx3", "name": "Zürich"},
            {"channel": "uhf-dv", "name": "Calling"},
            {"channel": "000", "name": null},
        ])),
        "the journal"
    );
    Ok(())
}

#[test]
fn a_plan_needs_channels_valid_names_and_no_repeats() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    for (set, clear, expected) in [
        (&[][..], &[][..], "give at least one"),
        (&["1000", "Name"][..], &[][..], "1000"),
        (&["wx11", "Name"][..], &[][..], "wx11"),
        (
            &["995", "Seventeen bytes!!"][..],
            &[][..],
            "at most 16 bytes",
        ),
        (&["995", "One"][..], &["995"][..], "more than once"),
        (&["wx1", "One"][..], &["wx1"][..], "more than once"),
    ] {
        let result = selection(report.clone(), set, clear).prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    let unchanged = selection(report, &[], &["995"]).prepare(&snapshot)?;
    assert_eq!(unchanged.replacements, Vec::<PageReplacement>::new());
    Ok(())
}

#[test]
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "channel-names",
            "apply",
            "--backup",
            "report.json",
            "--set",
            "995",
            "Batch 995",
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
