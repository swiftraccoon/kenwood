//! What a backup says about Reflector Terminal Mode.

use super::*;
use crate::memory::NotRead;
use crate::memory::configuration::fixture::standard;
use crate::types::{Address, Page};
use kenwood_schema::FieldValue;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_radio_that_is_ready_has_no_findings() -> TestResult {
    let profile = Profile::PmOff;
    let report = read(&fixture(profile)?, profile)?;
    assert_eq!(report.findings, []);
    Ok(())
}

#[test]
fn a_setting_that_was_not_read_is_named() -> TestResult {
    let identity = fixture(Profile::PmOff)?.identity().clone();
    let format = Page::new(Address::new(8)?, 40)?;
    let result = read(
        &Configuration::from_pages(identity, [(format, vec![0; 40])])?,
        Profile::PmOff,
    );
    let region = Field::ActivePm.descriptor()?.region(None)?;
    assert_eq!(
        result,
        Err(TerminalPreflightError::FieldDecode {
            field: Field::ActivePm.label(),
            source: SchemaError::NotRead {
                field: "pm.PmSelect",
                source: NotRead { region },
            },
        })
    );
    Ok(())
}

#[test]
fn nothing_outside_the_regions_is_needed() -> TestResult {
    for profile in Profile::ALL {
        let mut memory = fixture(profile)?;
        raw_byte(&mut memory, Field::MySelection.descriptor()?, profile, 5)?;
        let mut parts = Vec::new();
        for region in ReflectorTerminalPreflight::regions(profile) {
            let page = Page::new(Address::new(region.start())?, region.len() as usize)?;
            parts.push((page, memory.bytes(region)?.to_vec()));
        }
        let part = Configuration::from_pages(memory.identity().clone(), parts)?;
        assert!(!part.is_standard(), "it holds settings of {profile} only");
        let report = read(&part, profile);
        assert!(report.is_ok(), "{profile}: {report:?}");
        assert_eq!(report, read(&memory, profile), "{profile}");
    }
    Ok(())
}

#[test]
fn required_fields_cover_every_read_and_reuse_generated_menu_descriptors() -> TestResult {
    let fields = ReflectorTerminalPreflight::required_fields()?;
    assert_eq!(fields.len(), 17);
    let mut names = std::collections::HashSet::new();
    let profile = Profile::Pm5;
    for descriptor in fields {
        assert!(names.insert(descriptor.name));
        if descriptor.name == "format.Version" {
            assert_eq!(descriptor.base, 10);
            assert!(!descriptor.is_per_profile());
        } else {
            let generated = menu_field(descriptor.name).ok_or("missing generated descriptor")?;
            assert!(std::ptr::eq(
                descriptor,
                std::ptr::from_ref(&generated.descriptor)
            ));
        }
        if !descriptor.is_per_profile() {
            assert_eq!(
                descriptor.address(Some(profile))?,
                descriptor.address(None)?
            );
        }
    }
    for field in Field::SCALARS.into_iter().chain([
        Field::Rpt1,
        Field::Rpt2,
        Field::GatewayCallsign,
        Field::GatewayRepeaterServer,
    ]) {
        assert!(names.contains(field.descriptor()?.name));
    }
    for index in 0..6 {
        assert!(names.contains(Field::MyCallsign(index).descriptor()?.name));
    }
    Ok(())
}

#[test]
fn unknown_format_and_every_scalar_are_rejected_without_normalization() -> TestResult {
    let profile = Profile::PmOff;
    for raw in [1, 2, 0xFF] {
        let mut memory = fixture(profile)?;
        raw_byte(&mut memory, &FORMAT, profile, raw)?;
        assert_eq!(
            read(&memory, profile),
            Err(TerminalPreflightError::UnsupportedFormatVersion { actual: raw })
        );
    }
    for (field, values) in [
        (Field::ActivePm, &[6, 7, 0xFF][..]),
        (Field::UsbFunction, &[2, 0xFF][..]),
        (Field::GatewayRoute, &[3, 0xFF][..]),
        (Field::GatewayMode, &[3, 0xFF][..]),
        (Field::MySelection, &[6, 0xFF][..]),
        (Field::TerminalMode, &[2, 0xFF][..]),
    ] {
        for &value in values {
            let mut memory = fixture(profile)?;
            raw_byte(&mut memory, field.descriptor()?, profile, value)?;
            assert_eq!(read(&memory, profile), Err(field.unknown(value)));
        }
    }
    Ok(())
}

#[test]
fn the_settings_are_those_of_the_profile_and_its_selected_callsign() -> TestResult {
    let profile = Profile::Pm5;
    let mut memory = fixture(profile)?;
    raw_byte(&mut memory, Field::MySelection.descriptor()?, profile, 5)?;
    set_text(&mut memory, Field::MyCallsign(5), profile, "N0ABC  B")?;
    set_text(&mut memory, Field::Rpt1, profile, "N0RPT  A")?;
    set_text(&mut memory, Field::Rpt2, profile, "N0RPT  G")?;
    raw_byte(&mut memory, Field::UsbFunction.descriptor()?, profile, 1)?;
    raw_byte(&mut memory, Field::GatewayRoute.descriptor()?, profile, 1)?;
    raw_byte(&mut memory, Field::GatewayMode.descriptor()?, profile, 2)?;
    raw_byte(&mut memory, Field::TerminalMode.descriptor()?, profile, 1)?;
    let original = memory.clone();
    let report = read(&memory, profile)?;
    assert_eq!(report.profile, profile);
    assert_eq!(report.active_profile, profile);
    assert_eq!(report.selected_my_callsign.index(), 5);
    assert_eq!(report.selected_my_callsign.to_string(), "6");
    assert_eq!(report.my_callsign, "N0ABC  B");
    assert_eq!(report.rpt1, "N0RPT  A");
    assert_eq!(report.rpt2, "N0RPT  G");
    assert_eq!(report.gateway_callsign, "W1AW   Z");
    assert_eq!(report.gateway_repeater_server, "gw.example.com");
    assert_eq!(report.usb_function, TerminalUsbFunction::MassStorage);
    assert_eq!(report.gateway_route, TerminalGatewayRoute::ControlPanel);
    assert_eq!(report.gateway_mode, TerminalGatewayMode::Terminal);
    assert_eq!(report.terminal_mode, TerminalMode::Repeater);
    assert_eq!(
        report.findings,
        vec![
            TerminalFinding::RouteMismatch,
            TerminalFinding::MassStorage,
            TerminalFinding::WrongTerminalMode,
            TerminalFinding::GatewayAlreadyActive,
        ]
    );
    assert_eq!(memory, original);
    Ok(())
}

#[test]
fn missing_callsign_is_distinct_from_a_conservative_suffix_warning() -> TestResult {
    let profile = Profile::PmOff;
    for text in ["", " ", "        "] {
        let mut memory = fixture(profile)?;
        set_text(&mut memory, Field::MyCallsign(0), profile, text)?;
        let report = read(&memory, profile)?;
        assert_eq!(report.my_callsign, text);
        assert_eq!(report.findings, vec![TerminalFinding::MissingMyCallsign]);
    }
    for text in [
        "N0ABC", "N0ABC   ", "N0ABC  G", "N0ABC  I", "N0ABC  S", "N0ABC  1",
    ] {
        let mut memory = fixture(profile)?;
        set_text(&mut memory, Field::MyCallsign(0), profile, text)?;
        let report = read(&memory, profile)?;
        assert_eq!(report.my_callsign, text);
        assert_eq!(
            report.findings,
            vec![TerminalFinding::MyCallsignSuffixNeedsReview]
        );
    }
    Ok(())
}

#[test]
fn missing_gateway_identity_is_reported_separately() -> TestResult {
    let profile = Profile::PmOff;
    for text in ["", " ", "        "] {
        let mut memory = fixture(profile)?;
        set_text(&mut memory, Field::GatewayCallsign, profile, text)?;
        let report = read(&memory, profile)?;
        assert_eq!(report.gateway_callsign, text);
        assert_eq!(
            report.findings,
            vec![TerminalFinding::MissingGatewayCallsign]
        );
    }
    for text in [String::new(), " ".to_owned(), " ".repeat(64)] {
        let mut memory = fixture(profile)?;
        set_text(&mut memory, Field::GatewayRepeaterServer, profile, &text)?;
        let report = read(&memory, profile)?;
        assert_eq!(report.gateway_repeater_server, text);
        assert_eq!(
            report.findings,
            vec![TerminalFinding::MissingGatewayRepeaterServer]
        );
    }
    let mut memory = fixture(profile)?;
    set_text(&mut memory, Field::GatewayCallsign, profile, "")?;
    set_text(&mut memory, Field::GatewayRepeaterServer, profile, "")?;
    let report = read(&memory, profile)?;
    assert_eq!(
        report.findings,
        vec![
            TerminalFinding::MissingGatewayCallsign,
            TerminalFinding::MissingGatewayRepeaterServer,
        ]
    );
    Ok(())
}

#[test]
fn gateway_callsign_and_repeater_server_are_read_with_exact_text() -> TestResult {
    let profile = Profile::Pm2;
    let mut memory = fixture(profile)?;
    set_text(&mut memory, Field::GatewayCallsign, profile, "W1AW   Z")?;
    set_text(
        &mut memory,
        Field::GatewayRepeaterServer,
        profile,
        "gw.example.com:1234/Path-1",
    )?;
    let report = read(&memory, profile)?;
    assert_eq!(report.gateway_callsign, "W1AW   Z");
    assert_eq!(report.gateway_repeater_server, "gw.example.com:1234/Path-1");
    assert_eq!(report.findings, []);
    Ok(())
}

#[test]
fn unsafe_text_and_invalid_encoding_are_rejected_in_every_read_string() -> TestResult {
    let profile = Profile::PmOff;
    for field in [
        Field::MyCallsign(0),
        Field::Rpt1,
        Field::Rpt2,
        Field::GatewayCallsign,
    ] {
        for (value, character) in [
            ("AB\0CD", '\0'),
            ("ABC\n", '\n'),
            ("AbC", 'b'),
            ("AB/C", '/'),
            ("ABé", 'é'),
        ] {
            let mut memory = fixture(profile)?;
            raw_text(&mut memory, field, profile, value)?;
            assert_eq!(
                read(&memory, profile),
                Err(TerminalPreflightError::UnsafeText {
                    field: field.label(),
                    character
                }),
                "a text that this crate would not write can still be stored"
            );
        }
        let mut memory = fixture(profile)?;
        raw_byte(&mut memory, field.descriptor()?, profile, 0xFF)?;
        assert!(
            matches!(read(&memory, profile), Err(TerminalPreflightError::InvalidUtf8 { field: label, .. }) if label == field.label())
        );
    }
    let field = Field::GatewayRepeaterServer;
    for (value, character) in [
        ("AB\0CD", '\0'),
        ("ABC\n", '\n'),
        ("AB\tC", '\t'),
        ("ABé", 'é'),
    ] {
        let mut memory = fixture(profile)?;
        raw_text(&mut memory, field, profile, value)?;
        assert_eq!(
            read(&memory, profile),
            Err(TerminalPreflightError::UnsafeText {
                field: field.label(),
                character
            })
        );
    }
    let mut memory = fixture(profile)?;
    raw_byte(&mut memory, field.descriptor()?, profile, 0xFF)?;
    assert!(
        matches!(read(&memory, profile), Err(TerminalPreflightError::InvalidUtf8 { field: label, .. }) if label == field.label())
    );
    Ok(())
}

#[test]
fn selected_entry_only_is_decoded_and_spaces_are_preserved() -> TestResult {
    let profile = Profile::Pm3;
    let mut memory = fixture(profile)?;
    raw_byte(
        &mut memory,
        Field::MyCallsign(1).descriptor()?,
        profile,
        0xFF,
    )?;
    set_text(&mut memory, Field::Rpt1, profile, "DIRECT  ")?;
    set_text(&mut memory, Field::Rpt2, profile, "AB CD")?;
    let report = read(&memory, profile)?;
    assert_eq!(report.selected_my_callsign.index(), 0);
    assert_eq!(report.rpt1, "DIRECT  ");
    assert_eq!(report.rpt2, "AB CD");
    Ok(())
}

#[test]
fn another_route_mode_or_profile_in_use_is_a_finding() -> TestResult {
    let profile = Profile::Pm4;
    let mut memory = fixture(profile)?;
    raw_byte(&mut memory, Field::ActivePm.descriptor()?, profile, 0)?;
    raw_byte(&mut memory, Field::GatewayMode.descriptor()?, profile, 1)?;
    raw_byte(&mut memory, Field::GatewayRoute.descriptor()?, profile, 2)?;
    let report = read(&memory, profile)?;
    assert_eq!(report.gateway_route, TerminalGatewayRoute::Bluetooth);
    assert_eq!(report.gateway_mode, TerminalGatewayMode::Direct);
    assert_eq!(report.active_profile, Profile::PmOff);
    assert_eq!(
        report.findings,
        vec![
            TerminalFinding::RouteMismatch,
            TerminalFinding::ProfileNotInUse,
            TerminalFinding::GatewayAlreadyActive
        ]
    );
    raw_byte(&mut memory, Field::GatewayRoute.descriptor()?, profile, 1)?;
    let report =
        ReflectorTerminalPreflight::read(&memory, profile, TerminalUsbRoute::ControlPanel)?;
    assert!(!report.findings.contains(&TerminalFinding::RouteMismatch));
    Ok(())
}

#[test]
fn display_labels_never_leak_generated_member_names() -> TestResult {
    assert_eq!(TerminalUsbRoute::MainUnit.to_string(), "USB (Main Unit)");
    assert_eq!(TerminalUsbRoute::ControlPanel.to_string(), "USB (Panel)");
    assert_eq!(TerminalGatewayRoute::Bluetooth.to_string(), "Bluetooth");
    assert_eq!(
        TerminalUsbFunction::ComAndAudio.to_string(),
        "COM+AF In/Out"
    );
    assert_eq!(TerminalGatewayMode::Terminal.to_string(), "Terminal Mode");
    assert_eq!(TerminalMode::Reflector.to_string(), "Reflector TERM Mode");
    for field in Field::SCALARS {
        let error = field.unknown(0xFF).to_string();
        assert!(error.contains(field.label()));
        assert!(!error.contains(field.descriptor()?.name));
    }
    for field in [Field::GatewayCallsign, Field::GatewayRepeaterServer] {
        let error = field.unknown(0xFF).to_string();
        assert!(error.contains(field.label()));
        assert!(!error.contains(field.descriptor()?.name));
    }
    Ok(())
}

fn fixture(profile: Profile) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0)?;
    raw_byte(
        &mut memory,
        Field::ActivePm.descriptor()?,
        profile,
        profile.index(),
    )?;
    set_text(&mut memory, Field::MyCallsign(0), profile, "N0CALL A")?;
    set_text(&mut memory, Field::Rpt1, profile, "DIRECT")?;
    set_text(&mut memory, Field::Rpt2, profile, "DIRECT")?;
    set_text(&mut memory, Field::GatewayCallsign, profile, "W1AW   Z")?;
    set_text(
        &mut memory,
        Field::GatewayRepeaterServer,
        profile,
        "gw.example.com",
    )?;
    Ok(memory)
}

fn set_text(memory: &mut Configuration, field: Field, profile: Profile, value: &str) -> TestResult {
    memory.set_field(field.descriptor()?, Some(profile), FieldValue::Text(value))?;
    Ok(())
}

/// Store `value` without any check, filled with NUL.
fn raw_text(memory: &mut Configuration, field: Field, profile: Profile, value: &str) -> TestResult {
    let region = field.descriptor()?.region(Some(profile))?;
    memory.bytes_mut(region)?.fill(0);
    memory.put(region.start(), value.as_bytes())?;
    Ok(())
}

/// Store `value` in the first byte of `field` without any check.
fn raw_byte(
    memory: &mut Configuration,
    field: &FieldDescriptor,
    profile: Profile,
    value: u8,
) -> TestResult {
    memory.put(field.region(Some(profile))?.start(), &[value])?;
    Ok(())
}

fn read(
    memory: &Configuration,
    profile: Profile,
) -> Result<ReflectorTerminalPreflight, TerminalPreflightError> {
    ReflectorTerminalPreflight::read(memory, profile, TerminalUsbRoute::MainUnit)
}
