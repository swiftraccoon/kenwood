//! Memory channel stores and clears planned from backup reports: the pages
//! and journal description they produce, the refusals and the endpoint gate.

use std::path::Path;

use super::*;
use crate::mcp::channels::tests::{TestError, stored_patches};
use crate::mcp::snapshot::tests::patched_backup;
use crate::mcp::vfo::tests::vfo_patches;

type TestResult = Result<(), TestError>;

/// A backup holding the channel listing fixture's tables (regular channel 5
/// stored at 146.520 MHz FM) and the bench VFO memory (band A's current
/// record at 145.190 MHz FM).
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    let mut patches = stored_patches()?;
    patches.extend(vfo_patches());
    patched_backup(directory, &patches)
}

fn selection(backup: PathBuf, store: &[(&str, &str)], clear: &[&str]) -> EditSelection {
    EditSelection {
        backup,
        edit: None,
        fields: Fields::default(),
        store: store
            .iter()
            .flat_map(|(channel, source)| [(*channel).to_owned(), (*source).to_owned()])
            .collect(),
        clear: clear.iter().map(|channel| (*channel).to_owned()).collect(),
    }
}

fn pages(prepared: &Prepared) -> Vec<u32> {
    prepared
        .writes()
        .map(|replacement| replacement.page().address().as_u32())
        .collect()
}

fn guards(prepared: &Prepared) -> Vec<u32> {
    prepared
        .replacements
        .iter()
        .filter(|page| page.is_noop())
        .map(|page| page.page().address().as_u32())
        .collect()
}

fn request(options: &[&str]) -> AppResult<EditSelection> {
    let words = ["mcp", "channels", "preview", "--backup", "report.json"]
        .into_iter()
        .chain(options.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let crate::mcp::McpCommand::Channels(channels) = crate::mcp::parse(&words)? else {
        return Err("expected channels".into());
    };
    let crate::mcp::channels::ChannelsCommand::Preview(selection) = channels.command else {
        return Err("expected preview".into());
    };
    Ok(selection)
}

#[test]
fn a_vfo_repeater_edit_guards_the_source_and_writes_three_tables() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let prepared = request(&[
        "--store",
        "041",
        "a",
        "--frequency",
        "146.940",
        "--mode",
        "fm",
        "--offset=-0.600",
        "--tone",
        "88.5",
        "--name",
        "Club",
        "--group",
        "12",
        "--lockout",
        "on",
        "--step",
        "12.5",
    ])?
    .prepare(&snapshot)?;
    assert_eq!(
        guards(&prepared),
        [0x5_0100],
        "compare the VFO before writing"
    );
    assert_eq!(pages(&prepared), [0x2000, 0x4600, 0x1_0200]);
    let change = prepared.changes.first().ok_or("no edit")?;
    for part in [
        "146.940000 MHz FM",
        "offset -",
        "tone 88.5 Hz",
        "12.5 kHz",
        "name \"Club\"",
        "group 12",
        "lockout on",
    ] {
        assert!(change.after.contains(part), "{part}: {}", change.after);
    }
    let fields = change.record.as_deref().ok_or("no ME record")?;
    assert!(fields.starts_with("0146940000,0000600000,6,"), "{fields}");
    assert!(fields.ends_with(",1"), "scan lockout: {fields}");
    Ok(())
}

#[test]
fn editing_in_place_guards_unchanged_pages_and_previews_digital_fields() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let prepared = request(&[
        "--edit",
        "005",
        "--mode",
        "dv",
        "--split",
        "446.100",
        "--tx-step",
        "25",
        "--urcall",
        "W1AW",
        "--digital-squelch",
        "code",
        "--digital-code",
        "7",
        "--reverse",
        "on",
    ])?
    .prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x4000]);
    assert_eq!(guards(&prepared), [0x2000, 0x1_0000]);
    let change = prepared.changes.first().ok_or("no edit")?;
    for part in [
        "446.100000 MHz",
        "TX step 25 kHz",
        "W1AW",
        "code squelch",
        "code 07",
        "reverse",
    ] {
        assert!(change.after.contains(part), "{part}: {}", change.after);
    }
    let same = request(&["--edit", "005", "--lockout", "off"])?.prepare(&snapshot)?;
    assert!(pages(&same).is_empty(), "a guard is never a write");
    let copy = request(&["--store", "990", "005", "--cross", "88.5/D023"])?.prepare(&snapshot)?;
    assert_eq!(guards(&copy), [0x2000, 0x4000, 0x1_0000, 0x1_3D00]);
    let change = copy.changes.first().ok_or("no copy")?;
    assert!(
        change.after.contains("opens on DCS D023"),
        "{}",
        change.after
    );
    Ok(())
}

#[test]
fn reject_ambiguous_or_out_of_range_channel_fields() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let invalid: &[&[&str]] = &[
        &["--tone", "88.51"],
        &["--tone", "100.1"],
        &["--dcs", "999"],
        &["--ctcss", "88.5", "--tone", "off"],
        &["--cross", "D023/D025"],
        &["--offset", "30"],
        &["--offset", "0", "--split", "145"],
        &["--group", "30"],
        &["--name", "Club", "--clear-name"],
        &["--digital-code", "100"],
        &["--digital-squelch", "invalid"],
        &["--urcall", "123456789"],
        &["--lockout", "maybe"],
    ];
    for options in invalid {
        assert!(
            request(&[&["--edit", "005"][..], *options].concat()).is_err(),
            "{options:?}"
        );
    }
    for options in [
        &["--edit", "005"][..],
        &["--edit", "006", "--dcs", "023"],
        &["--clear", "005", "--tone", "off"],
        &[
            "--store", "005", "a", "--store", "006", "b", "--ctcss", "88.5",
        ],
        &["--store", "pri", "a", "--group", "1"],
    ] {
        assert!(request(options)?.prepare(&snapshot).is_err(), "{options:?}");
    }
    Ok(())
}

#[test]
fn a_store_from_a_band_writes_the_priority_flag_and_record() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = selection(report, &[("pri", "a")], &[]).prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x3100, 0xF700]);
    let description = description(&prepared);
    let change = description
        .get("memory_channels")
        .and_then(|changes| changes.get(0))
        .ok_or("one change")?;
    assert_eq!(change.get("channel"), Some(&json!("Pri")));
    assert_eq!(change.get("before"), Some(&json!("empty")));
    let after = change.get("after").and_then(Value::as_str).ok_or("after")?;
    assert!(after.starts_with("145.190000 MHz FM,"), "{after}");
    let record = change
        .get("record")
        .and_then(Value::as_str)
        .ok_or("record fields")?;
    assert!(record.starts_with("0145190000,0000600000,"), "{record}");
    assert!(record.ends_with(",0"), "no lockout: {record}");
    Ok(())
}

#[test]
fn a_store_copies_a_stored_channel_and_a_clear_empties_one() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = selection(report, &[("990", "005")], &["005"]).prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x2000, 0x2F00, 0x4000, 0xE500]);
    let [clear, copy] = prepared.changes.as_slice() else {
        return Err("expected a clear and a store".into());
    };
    assert!(
        clear.before.starts_with("146.520000 MHz FM,"),
        "{}",
        clear.before
    );
    assert_eq!(clear.after, "empty");
    assert_eq!(clear.record, None);
    assert_eq!(copy.before, "empty");
    assert!(
        copy.after.starts_with("146.520000 MHz FM,"),
        "{}",
        copy.after
    );
    assert!(copy.record.is_some(), "the copy has a record");
    Ok(())
}

#[test]
fn an_edit_needs_valid_channels_and_stored_sources() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let cases = [
        (selection(report.clone(), &[], &[]), "give at least one"),
        (
            selection(report.clone(), &[("1000", "a")], &[]),
            "memory address \"1000\"",
        ),
        (
            selection(report.clone(), &[("990", "c")], &[]),
            "memory address \"c\"",
        ),
        (
            selection(report.clone(), &[("990", "006")], &[]),
            "source channel 006 is empty",
        ),
        (
            selection(report, &[("990", "a")], &["990"]),
            "planned more than once",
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
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "channels",
            "apply",
            "--backup",
            "report.json",
            "--clear",
            "990",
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
