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

/// The pages that are written, in their order.
fn pages(prepared: &Prepared) -> Vec<u32> {
    prepared
        .writes()
        .map(|replacement| replacement.page().address().as_u32())
        .collect()
}

/// The pages that are only compared, by address.
fn guards(prepared: &Prepared) -> Vec<u32> {
    let mut addresses: Vec<u32> = prepared
        .replacements
        .iter()
        .filter(|page| page.is_noop())
        .map(|page| page.page().address().as_u32())
        .collect();
    addresses.sort_unstable();
    addresses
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
        [0x5_0100, 0x5_0200],
        "compare the VFO before writing"
    );
    assert_eq!(pages(&prepared), [0x4600, 0x1_0200, 0x2000]);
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
fn an_edit_with_a_frequency_programs_an_empty_channel() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let repeater = ["--offset=-0.600", "--tone", "88.5", "--name", "Club"];
    let edit = [&["--edit", "041", "--frequency", "146.940"], &repeater[..]].concat();
    let prepared = request(&edit)?.prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0x4600, 0x1_0200, 0x2000]);
    let change = prepared.changes.first().ok_or("no edit")?;
    assert_eq!(change.before, "empty");
    let shown = "146.940000 MHz FM, offset -0.600000 MHz, step 5 kHz, tone 88.5 Hz, ";
    assert!(change.after.starts_with(shown), "{}", change.after);
    assert!(change.after.contains("name \"Club\""), "{}", change.after);

    let refused = request(&[&["--edit", "041"], &repeater[..]].concat())?.prepare(&snapshot);
    assert_eq!(
        refused.err().map(|error| error.to_string()),
        Some("channel 041 is empty; store a frequency in it first".to_owned()),
        "without one"
    );
    Ok(())
}

#[test]
fn a_dstar_channel_gets_its_repeaters_and_a_copy_keeps_them() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let after = |options: &[&str]| -> Result<String, TestError> {
        let prepared = request(options)?.prepare(&snapshot)?;
        let change = prepared.changes.first().ok_or("no edit")?;
        Ok(change.after.clone())
    };
    for (options, expected) in [
        (
            &["--mode", "dv", "--repeater", "n0call b"][..],
            "RPT1 \"N0CALL B\", RPT2 \"N0CALL B\", route repeater",
        ),
        (
            &[
                "--mode",
                "dr",
                "--repeater",
                "W1AW B",
                "--gateway",
                "W1AW   G",
            ],
            "RPT1 \"W1AW   B\", RPT2 \"W1AW   G\", route inter-zone",
        ),
        (
            &[
                "--mode",
                "dv",
                "--repeater",
                "W1AW B",
                "--other-repeater",
                "W1AW C",
            ],
            "RPT1 \"W1AW   B\", RPT2 \"W1AW   C\", route intra-zone",
        ),
    ] {
        let text = after(&[&["--edit", "005"], options].concat())?;
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let text = after(&["--edit", "005", "--mode", "dv", "--repeater", "direct"])?;
    assert!(!text.contains("RPT1"), "no repeater: {text}");

    // Channel 005 is locked out and uses a repeater.
    let mut memory = snapshot.configuration().clone();
    let mut channels = Channels::read(&memory)?;
    let locked = request(&[
        "--edit",
        "005",
        "--mode",
        "dv",
        "--repeater",
        "W1AW B",
        "--lockout",
        "on",
    ])?;
    channels.edit(MemoryChannelAddress::regular(5)?, &locked.fields.edit()?)?;
    channels.store(&mut memory)?;
    let channels = Channels::read(&memory)?;
    let (record, lockout) = read_source(&snapshot, &channels, "005", &mut Vec::new())?;
    assert!(lockout, "the lockout of the source");
    assert_eq!(record.rpt1.text(), "W1AW   B", "the repeater of the source");
    Ok(())
}

#[test]
fn a_channel_that_does_not_decode_can_be_replaced_and_cleared() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut patches = stored_patches()?;
    patches.extend(vfo_patches());
    // The frequency of channel 005.
    patches.extend((0x40C8..0x40CC).map(|address| (address, 0xFF)));
    let report = patched_backup(directory.path(), &patches)?;
    let snapshot = Snapshot::load(&report)?;
    for (store, clear) in [(&[("005", "a")][..], &[][..]), (&[][..], &["005"][..])] {
        let prepared = selection(report.clone(), store, clear).prepare(&snapshot)?;
        let change = prepared.changes.first().ok_or("no change")?;
        assert!(
            change.before.starts_with("undecodable: frequency"),
            "{}",
            change.before
        );
    }
    let edit = request(&["--edit", "005", "--lockout", "on"])?.prepare(&snapshot);
    assert!(edit.is_err(), "there is nothing to start from");
    Ok(())
}

#[test]
fn a_scan_limit_takes_no_lockout_over() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut patches = stored_patches()?;
    patches.extend(vfo_patches());
    // The flag of channel 005: its lockout.
    let _previous = patches.insert(0x2015, 1);
    let report = patched_backup(directory.path(), &patches)?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = selection(report, &[("006", "005"), ("l00", "005")], &[]).prepare(&snapshot)?;
    let [copy, limit] = prepared.changes.as_slice() else {
        return Err("expected two stores".into());
    };
    assert!(copy.after.ends_with("lockout on"), "{}", copy.after);
    assert!(limit.after.ends_with("lockout off"), "{}", limit.after);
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
        &["--gateway", "W1AW G"],
        &["--repeater", "123456789"],
        &["--mode", "dual"],
        &["--name", "Seventeen letters"],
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
        &["--store", "pri", "a", "--lockout", "on"],
        &["--edit", "005", "--mode", "dr"],
        &[
            "--edit",
            "005",
            "--repeater",
            "direct",
            "--gateway",
            "W1AW G",
        ],
    ] {
        assert!(request(options)?.prepare(&snapshot).is_err(), "{options:?}");
    }
    let both = ["--gateway", "W1AW G", "--other-repeater", "W1AW C"];
    let repeater = ["--edit", "005", "--repeater", "W1AW B"];
    assert!(request(&[repeater, both].concat()).is_err(), "one RPT2");
    Ok(())
}

/// The frequency and the offset of the same edit are those without reverse.
#[test]
fn reverse_exchanges_where_a_channel_receives_and_transmits() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let repeater = ["--edit", "005", "--frequency", "146.940", "--offset=-0.6"];
    let edit = request(&[&repeater[..], &["--reverse", "on"]].concat())?;
    let prepared = edit.prepare(&snapshot)?;
    let change = prepared.changes.first().ok_or("no edit")?;
    for part in [
        "146.340000 MHz FM, offset -0.600000 MHz",
        "reverse, transmits on 146.940000 MHz",
    ] {
        assert!(change.after.contains(part), "{part}: {}", change.after);
    }
    let fields = change.record.as_deref().ok_or("no ME record")?;
    assert!(fields.starts_with("0146340000,0000600000,"), "{fields}");

    let split = request(&["--edit", "005", "--split", "446.1", "--reverse", "on"])?;
    let refused = split.prepare(&snapshot).err().ok_or("it has no reverse")?;
    assert_eq!(
        refused.to_string(),
        "channel 005: a channel with a transmit frequency of its own has no reverse; exchange \
         its two frequencies instead"
    );
    Ok(())
}

#[test]
fn a_store_from_a_band_writes_the_priority_flag_and_record() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = selection(report, &[("pri", "a")], &[]).prepare(&snapshot)?;
    assert_eq!(pages(&prepared), [0xF700, 0x3100]);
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
    assert_eq!(pages(&prepared), [0xE500, 0x2000, 0x2F00, 0x4000]);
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
            "\"1000\" does not name",
        ),
        (
            selection(report.clone(), &[("990", "c")], &[]),
            "\"c\" does not name",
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
