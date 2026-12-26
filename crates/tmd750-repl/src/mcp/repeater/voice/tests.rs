//! Voice code listing and edits planned from backup reports: the lines, the
//! page an edit writes, its journal description, the refusals and the
//! endpoint gate.

use std::path::Path;

use kenwood_tmd750::memory::StoredText;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A backup without names and voice codes except Asia, Japan (`JPN`), India (no
/// code) and group 0, `JA1 : Kanto` (`JA1`).
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        for region in RepeaterNames::regions() {
            memory.bytes_mut(region)?.fill(0);
        }
        let mut names = RepeaterNames::read(memory)?;
        let (japan, kanto) = (CountryIndex::new(0)?, GroupIndex::new(0)?);
        names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
        names.set_country(japan, StoredText::new("Japan")?);
        names.set_country_voice(japan, VoiceCode::new("JPN")?);
        names.set_country(CountryIndex::new(1)?, StoredText::new("India")?);
        names.set_group(kanto, StoredText::new("JA1 : Kanto")?);
        names.set_group_voice(kanto, VoiceCode::new("JA1")?);
        names.store(memory)?;
        Ok(())
    })
}

fn edit(backup: PathBuf, country: Option<u8>, group: Option<u16>, code: Option<&str>) -> VoiceEdit {
    VoiceEdit {
        backup,
        country,
        group,
        code: code.map(str::to_owned),
        clear: code.is_none(),
    }
}

#[test]
fn the_listing_shows_each_named_or_coded_entry() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let names = RepeaterNames::read(snapshot.configuration())?;
    assert_eq!(
        name_lines(&names),
        [
            "World regions:",
            "    0 Asia",
            "Countries:",
            "    0 Japan: voice code JPN",
            "    1 India: no voice code",
            "Groups:",
            "    0 JA1 : Kanto: voice code JA1",
        ]
    );
    Ok(())
}

#[test]
fn an_edit_writes_the_page_of_its_code() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let country = edit(report.clone(), Some(1), None, Some("IND")).prepare(&snapshot)?;
    let pages: Vec<u32> = country
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x3600]);
    assert_eq!(
        description(&country).get("voice"),
        Some(&json!({
            "table": "country",
            "index": 1,
            "name": "India",
            "before": "",
            "after": "IND",
        }))
    );
    let group = edit(report, None, Some(0), None).prepare(&snapshot)?;
    assert_eq!(group.before.as_str(), "JA1");
    assert!(group.after.is_empty());
    let pages: Vec<u32> = group
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x3A00]);
    Ok(())
}

#[test]
fn an_edit_needs_one_entry_and_a_valid_code() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let mut both = edit(report.clone(), Some(1), None, Some("IND"));
    both.clear = true;
    let cases = [
        (
            edit(report.clone(), None, None, Some("IND")),
            "give --country",
        ),
        (both, "give --code"),
        (
            edit(report.clone(), Some(1), None, Some("ind")),
            "uppercase letters and digits",
        ),
        (edit(report, Some(150), None, Some("IND")), "no country 150"),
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
fn set_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "repeater",
            "voice",
            "set",
            "--backup",
            "report.json",
            "--country",
            "1",
            "--code",
            "IND",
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
        matches!(&refused, Err(error) if error.to_string().contains("voice set requires an explicit --port")),
        "{refused:?}"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
