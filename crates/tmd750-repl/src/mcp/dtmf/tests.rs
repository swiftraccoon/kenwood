//! DTMF and `EchoLink` memory edits planned from backup reports: the channel
//! and pages they change, the refusals, the journal description and the
//! endpoint gate.

use std::path::Path;

use kenwood_tmd750::types::Region;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A backup whose memories are empty except DTMF channel 1, which dials
/// `123` and is named `Home`.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    changed_backup(directory, fixture(), |memory| {
        let mut memories = DtmfMemories::default();
        memories.set_dtmf(DtmfChannel::new(1)?, DtmfMemoryEntry::new("Home", "123")?);
        memories.store(memory)?;
        Ok(())
    })
}

fn edit(
    backup: PathBuf,
    memory: Memory,
    channel: u8,
    entry: Option<(Option<&str>, Option<&str>)>,
) -> EditRequest {
    EditRequest {
        backup,
        memory,
        channel,
        name: entry.and_then(|(name, _)| name.map(str::to_owned)),
        code: entry.and_then(|(_, code)| code.map(str::to_owned)),
        clear: entry.is_none(),
    }
}

/// The channel before and after a change, in words.
fn change(prepared: &Prepared) -> [String; 2] {
    let (kind, channel) = (prepared.kind, prepared.channel);
    [&prepared.before, &prepared.after].map(|memories| show(memories, kind, channel))
}

fn pages(prepared: &Prepared) -> Vec<u32> {
    prepared
        .replacements
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect()
}

#[test]
fn an_edit_stores_one_channel_and_plans_the_pages_it_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(
        report.clone(),
        Memory::Dtmf,
        4,
        Some((Some("Office"), Some("555 1212"))),
    )
    .prepare(&snapshot)?;
    assert_eq!(
        change(&prepared),
        ["unused", "code \"555 1212\", name \"Office\""]
    );
    assert_eq!(pages(&prepared), [0x38, 0x100]);
    assert_eq!(
        description(&prepared).get("dtmf"),
        Some(&json!({
            "memory": "dtmf",
            "channel": 4,
            "before": null,
            "after": {"name": "Office", "code": "555 1212"},
        }))
    );
    let node =
        edit(report, Memory::EchoLink, 0, Some((None, Some("12345678")))).prepare(&snapshot)?;
    assert_eq!(change(&node), ["unused", "code \"12345678\", name \"\""]);
    assert_eq!(pages(&node), [0x200]);
    Ok(())
}

#[test]
fn a_channel_that_cannot_be_read_is_shown_and_can_be_changed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = changed_backup(directory.path(), fixture(), |memory| {
        DtmfMemories::default().store(memory)?;
        let code = Region::new(0x210, 0x212)?;
        memory.bytes_mut(code)?.copy_from_slice(b"1x");
        Ok(())
    })?;
    let snapshot = Snapshot::load(&report)?;
    let entry = Some((Some("Tür"), Some("1")));
    let prepared = edit(report, Memory::EchoLink, 2, entry).prepare(&snapshot)?;
    let [before, after] = change(&prepared);
    assert!(
        before.starts_with("cannot be read: ") && before.contains("no code"),
        "{before}"
    );
    assert_eq!(after, "code \"1\", name \"Tür\"");
    let kind = DtmfMemoryKind::EchoLink;
    let other = show(&prepared.before, kind, DtmfChannel::new(1)?);
    assert_eq!(other, "unused", "the reason belongs to one channel");
    Ok(())
}

#[test]
fn an_edit_needs_a_name_or_code_or_clear_and_a_radio_channel() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let mut incomplete = edit(report.clone(), Memory::Dtmf, 1, None);
    incomplete.clear = false;
    let cases = [
        (incomplete, "give --name"),
        (edit(report.clone(), Memory::Dtmf, 10, None), "CH0 to CH9"),
        (
            edit(report.clone(), Memory::Dtmf, 1, Some((None, Some("12a")))),
            "0-9, A-D",
        ),
        (
            edit(
                report.clone(),
                Memory::EchoLink,
                1,
                Some((Some("Nine char"), None)),
            ),
            "at most 8 bytes",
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
    let cleared = edit(report.clone(), Memory::Dtmf, 1, None).prepare(&snapshot)?;
    assert_eq!(change(&cleared), ["code \"123\", name \"Home\"", "unused"]);
    assert_eq!(pages(&cleared), [0x38, 0x100]);
    let unchanged = edit(report, Memory::EchoLink, 1, None).prepare(&snapshot)?;
    assert_eq!(unchanged.replacements, Vec::<PageReplacement>::new());
    Ok(())
}

#[test]
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "dtmf",
            "apply",
            "--backup",
            "report.json",
            "--memory",
            "echolink",
            "--channel",
            "2",
            "--code",
            "*123#",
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
