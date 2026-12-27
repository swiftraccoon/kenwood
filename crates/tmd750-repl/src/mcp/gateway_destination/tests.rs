//! Gateway destinations listed and planned from backup reports: the lines, the
//! page they change, the journal description, the refusals and the endpoint
//! gate.

use std::collections::BTreeMap;
use std::path::Path;

use super::*;
use crate::mcp::snapshot::tests::patched_backup;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A backup with PM1 in use. PM Off calls `CQCQCQ` in every mode, as a new
/// radio does, and the bytes of PM1 are no text in Direct Mode.
fn backup(directory: &Path) -> Result<PathBuf, TestError> {
    let mut patches = BTreeMap::from([(10, 0), (0x4_F009, 1)]);
    let mut put = |address: u32, bytes: &[u8]| {
        for (address, byte) in (address..).zip(bytes) {
            let _previous = patches.insert(address, *byte);
        }
    };
    put(0x5_1060, b"CQCQCQ\0\0CQCQCQ\0\0\xFF");
    put(0x5_108E, b"\x92CQCQCQ\0\0");
    put(0x5_3060, b"/W1AW  B\xFFW1AW\0\0\0\x00");
    put(0x5_308E, b"\x80CQCQCQ\0\0");
    patched_backup(directory, &patches)
}

/// The change of these arguments of `preview`.
fn edit(report: &Path, arguments: &[&str]) -> Result<EditRequest, TestError> {
    let start = ["gateway-destination", "preview", "--backup"].map(Into::into);
    let words = start
        .into_iter()
        .chain([report.as_os_str().to_owned()])
        .chain(arguments.iter().map(Into::into));
    let request = GatewayDestinationRequest::try_parse_from(words)?;
    match request.command {
        GatewayDestinationCommand::Preview(edit) => Ok(edit),
        other => Err(format!("a preview, not {other:?}").into()),
    }
}

#[test]
fn a_list_has_the_three_destinations_of_a_profile() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load(&backup(directory.path())?)?;
    let lines = |profile: Option<Profile>| -> Result<Vec<String>, TestError> {
        let profile = profile::or_in_use(profile, &snapshot)?;
        let destinations = GatewayDestinations::read(snapshot.configuration(), profile)?;
        Ok(list_lines(&destinations))
    };
    assert_eq!(
        lines(Some(Profile::PmOff))?,
        [
            "PM Off Reflector TERM Mode: Use Reflector.",
            "PM Off Repeater TERM Mode: Use Reflector.",
            "PM Off Direct Mode: CQCQCQ.",
        ]
    );
    assert_eq!(
        lines(None)?,
        [
            "PM1 Reflector TERM Mode: Use Reflector.",
            "PM1 Repeater TERM Mode: /W1AW  B.",
            "PM1 Direct Mode: unreadable.",
        ],
        "PM1 is in use"
    );
    Ok(())
}

#[test]
fn a_change_reaches_only_the_destinations_that_are_given() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let arguments = [
        "--profile",
        "pm-off",
        "--reflector-terminal",
        "ref030c",
        "--direct",
        "unlink reflector",
    ];
    let prepared = edit(&report, &arguments)?.prepare(&snapshot)?;
    assert_eq!(
        edit_lines(&prepared),
        [
            "PM Off Reflector TERM Mode: Use Reflector -> Link to Reflector REF030C.",
            "PM Off Direct Mode: CQCQCQ -> Unlink Reflector.",
        ]
    );
    let [replacement] = prepared.replacements.as_slice() else {
        return Err("both are in one page".into());
    };
    assert_eq!(replacement.page().address().as_u32(), 0x5_1000);
    let written = replacement.replacement();
    assert_eq!(
        written.get(0x60..0x71),
        Some(b"CQCQCQ\0\0       U\x02".as_slice())
    );
    assert_eq!(
        written.get(0x8E..0x97),
        Some(b"\xA2REF030CL".as_slice()),
        "the lower half of the kind stays"
    );
    assert_eq!(
        Value::Object(description(&prepared)),
        json!({"gateway_destination": {
            "slot": 0,
            "before": {
                "reflector_terminal": {"kind": "use_reflector"},
                "repeater_terminal": {"kind": "use_reflector"},
                "direct": {"kind": "callsign", "callsign": "CQCQCQ"},
            },
            "after": {
                "reflector_terminal": {"kind": "link", "module": "REF030C"},
                "repeater_terminal": {"kind": "use_reflector"},
                "direct": {"kind": "unlink"},
            },
        }})
    );
    Ok(())
}

#[test]
fn the_profile_in_use_is_changed_unless_another_is_given() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(&report, &["--direct", "Echo Test"])?.prepare(&snapshot)?;
    assert_eq!(
        edit_lines(&prepared),
        ["PM1 Direct Mode: unreadable -> Echo Test."]
    );
    assert_eq!(
        description(&prepared)
            .get("gateway_destination")
            .and_then(|change| change.pointer("/before/direct")),
        Some(&Value::Null)
    );
    let unchanged = ["--repeater-terminal", "/w1aw  b"];
    let unchanged = edit(&report, &unchanged)?.prepare(&snapshot)?;
    assert!(
        unchanged.replacements.is_empty(),
        "the radio has this already"
    );
    Ok(())
}

/// The radio keeps one kind for both, by which it chooses the words that it
/// shows.
#[test]
fn both_term_modes_together_show_the_words_for_reflector_term_mode() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let both = [
        "--reflector-terminal",
        "use reflector",
        "--repeater-terminal",
        "echo test",
    ];
    let prepared = edit(&report, &both)?.prepare(&Snapshot::load(&report)?)?;
    let [replacement] = prepared.replacements.as_slice() else {
        return Err("both are in one page".into());
    };
    let kind = replacement.replacement().get(0x8E);
    assert_eq!(kind, Some(&0x90), "that of Use Reflector");
    Ok(())
}

#[test]
fn a_change_needs_a_destination_that_the_radio_knows() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path())?;
    let nothing = edit(&report, &[])?.prepare(&Snapshot::load(&report)?);
    assert!(
        matches!(&nothing, Err(error) if error.to_string().contains("--direct")),
        "{:?}",
        nothing.err().map(|error| error.to_string())
    );
    let unknown = edit(&report, &["--direct", "reflector 30"]);
    assert!(
        matches!(&unknown, Err(error) if error.to_string().contains("Use Reflector")),
        "the message names the choices: {unknown:?}"
    );
    Ok(())
}

#[test]
fn apply_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "gateway-destination",
            "apply",
            "--backup",
            "report.json",
            "--direct",
            "use reflector",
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
