//! Tests for the offline Terminal commands over synthetic backup fixtures.

use super::*;
use crate::mcp::snapshot::tests::{changed, fixture, write_new};
use kenwood_schema::FieldValue;
use kenwood_tmd750::memory::{TerminalFinding, menu_field};
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::{Configuration, FirmwareIdentity, Identity, RadioModel, RadioType, Region};
use std::path::Path;

type TestResult = AppResult<()>;

fn request(path: &Path) -> PreflightRequest {
    PreflightRequest {
        backup: path.to_owned(),
        profile: Profile::PmOff,
        interface: UsbInterface::MainUsb,
    }
}

/// Write a backup that holds `memory`.
pub(super) fn write_fixture(path: &Path, memory: &Configuration) -> TestResult {
    let document = changed(fixture(), |stored| {
        stored.clone_from(memory);
        Ok(())
    })?;
    write_new(path, &document)
}

/// What a standard backup reads, with every byte zero.
pub(super) fn blank_fixture() -> AppResult<Configuration> {
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    };
    let pages = regions::menu_regions().into_iter().flat_map(Region::pages);
    let blank = pages.map(|page| (page, vec![0; page.len()]));
    Ok(Configuration::from_pages(identity, blank)?)
}

pub(super) fn set(
    memory: &mut Configuration,
    name: &str,
    profile: Profile,
    value: FieldValue<'_>,
) -> TestResult {
    let field = menu_field(name).ok_or("fixture field missing")?;
    memory.set_field(&field.descriptor, Some(profile), value)?;
    Ok(())
}

#[test]
fn parser_requires_a_profile_and_an_interface_and_exposes_no_write_surface() -> TestResult {
    let arguments = [
        "terminal",
        "preflight",
        "--backup",
        "Capture Case/report.json",
        "--profile",
        "pm5",
        "--interface",
        "panel-usb",
    ];
    let parsed = TerminalRequest::try_parse_from(arguments)?;
    let TerminalCommand::Preflight(parsed) = parsed.command else {
        return Err("expected preflight command".into());
    };
    assert_eq!(parsed.backup, PathBuf::from("Capture Case/report.json"));
    assert_eq!(parsed.profile, Profile::Pm5);
    assert_eq!(parsed.interface, UsbInterface::PanelUsb);
    for additional in [
        &["--output", "patch.json"][..],
        &["--write"][..],
        &["--activate"][..],
        &["--interpret-unqualified"][..],
    ] {
        let args: Vec<_> = arguments.iter().chain(additional).copied().collect();
        assert!(TerminalRequest::try_parse_from(args).is_err());
    }
    for invalid in [
        vec![
            "terminal",
            "preflight",
            "--backup",
            "x",
            "--interface",
            "main-usb",
        ],
        vec!["terminal", "preflight", "--backup", "x", "--profile", "pm1"],
        vec![
            "terminal",
            "preflight",
            "--backup",
            "x",
            "--profile",
            "pm6",
            "--interface",
            "main-usb",
        ],
        vec![
            "terminal",
            "preflight",
            "--backup",
            "x",
            "--profile",
            "pm1",
            "--interface",
            "bluetooth",
        ],
    ] {
        assert!(TerminalRequest::try_parse_from(invalid).is_err());
    }
    Ok(())
}

#[test]
fn output_names_the_backup_identity_and_never_claims_live_readiness() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("backup.json");
    let mut memory = blank_fixture()?;
    set(
        &mut memory,
        "dv.GatewayCallsign",
        Profile::PmOff,
        FieldValue::Text("N0ABC  A"),
    )?;
    set(
        &mut memory,
        "dv.GatewayRepeaterServer",
        Profile::PmOff,
        FieldValue::Text("REF001"),
    )?;
    write_fixture(&path, &memory)?;
    let original = std::fs::read(&path)?;
    let snapshot = Snapshot::load(&path)?;
    let report = assess(&request(&path), &snapshot)?;
    assert_eq!(report.findings, vec![TerminalFinding::MissingMyCallsign]);
    let output = describe(&snapshot, &report)?.join("\n");
    for expected in [
        "Historical backup only",
        "current radio state is unknown",
        "firmware 1.02",
        "Profile asked for: PM Off; profile in use in the backup: PM Off.",
        "No radio endpoints enumerated or opened",
        "No PM recalled, text normalized, patch generated, or settings changed",
        "Active DV Gateway rejects CAT on its assigned interface",
        "Main-unit ID/FV/TY/GW queries were observed on firmware 1.02",
        "with Terminal selected and the Gateway routed to panel USB",
    ] {
        assert!(output.contains(expected), "missing {expected}: {output}");
    }
    assert!(
        !output.contains("Another port's CAT access and automatic exit are unqualified"),
        "the bounded alternate-port CAT observation must not be discarded"
    );
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}

#[test]
fn selected_pm_and_my_entry_are_never_substituted_with_populated_defaults() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("backup.json");
    let profile = Profile::Pm5;
    let mut memory = blank_fixture()?;
    set(
        &mut memory,
        "dv.MyCallsignSelectDvGateway",
        profile,
        FieldValue::Unsigned(5),
    )?;
    set(
        &mut memory,
        "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
        profile,
        FieldValue::Text("N0ABC  A"),
    )?;
    set(
        &mut memory,
        "radio.DvGatewayInterface",
        profile,
        FieldValue::Unsigned(1),
    )?;
    set(
        &mut memory,
        "dv.GatewayCallsign",
        profile,
        FieldValue::Text("N0ABC  A"),
    )?;
    set(
        &mut memory,
        "dv.GatewayRepeaterServer",
        profile,
        FieldValue::Text("REF001"),
    )?;
    write_fixture(&path, &memory)?;
    let snapshot = Snapshot::load(&path)?;
    let mut request = request(&path);
    request.profile = profile;
    let report = assess(&request, &snapshot)?;
    assert_eq!(report.profile, Profile::Pm5);
    assert_eq!(report.active_profile, Profile::PmOff);
    assert_eq!(report.selected_my_callsign.index(), 5);
    assert_eq!(report.my_callsign, "");
    assert_eq!(
        report.findings,
        vec![
            TerminalFinding::MissingMyCallsign,
            TerminalFinding::RouteMismatch,
            TerminalFinding::ProfileNotInUse,
        ]
    );
    request.interface = UsbInterface::PanelUsb;
    assert!(
        !assess(&request, &snapshot)?
            .findings
            .contains(&TerminalFinding::RouteMismatch)
    );
    Ok(())
}

#[test]
fn offline_dispatch_handles_both_success_and_missing_backup_without_endpoint_selection()
-> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("backup.json");
    let command = super::super::McpCommand::Terminal(TerminalRequest {
        command: TerminalCommand::Preflight(request(&path)),
    });
    command.validate_endpoint_selection(false)?;
    let missing =
        super::super::run_offline(&command).ok_or("offline command dispatched as live")?;
    assert!(missing.is_err());
    assert!(!path.exists());
    write_fixture(&path, &blank_fixture()?)?;
    let original = std::fs::read(&path)?;
    super::super::run_offline(&command).ok_or("offline command dispatched as live")??;
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
    Ok(())
}

#[test]
fn even_conflict_free_output_does_not_claim_a_radio_is_ready() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("backup.json");
    let mut memory = blank_fixture()?;
    set(
        &mut memory,
        "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
        Profile::PmOff,
        FieldValue::Text("N0ABC  A"),
    )?;
    set(
        &mut memory,
        "dv.GatewayCallsign",
        Profile::PmOff,
        FieldValue::Text("N0ABC  A"),
    )?;
    set(
        &mut memory,
        "dv.GatewayRepeaterServer",
        Profile::PmOff,
        FieldValue::Text("REF001"),
    )?;
    write_fixture(&path, &memory)?;
    let snapshot = Snapshot::load(&path)?;
    let report = assess(&request(&path), &snapshot)?;
    assert_eq!(report.findings, Vec::<TerminalFinding>::new());
    let output = describe(&snapshot, &report)?.join("\n");
    assert!(output.contains("No conflicts found by these offline checks"));
    assert!(output.contains("current radio state is unknown"));
    assert!(
        output.contains("Main-unit ID/FV/TY/GW queries were observed on firmware 1.02"),
        "the bounded alternate-port CAT finding must remain explicit"
    );
    assert!(
        output.contains("Active DV Gateway rejects CAT on its assigned interface"),
        "the interface conflict must stay in conflict-free output"
    );
    Ok(())
}
