//! Pure assignment, whole-page binding, and active-state guard tests.

use super::*;
use crate::memory::configuration::fixture::{self, identity};
use crate::types::{Address, FirmwareIdentity, RadioType};
use kenwood_schema::ChoiceError;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

fn assignment(name: &str, profile: Profile, text: &str) -> Result<MenuAssignment, MenuUpdateError> {
    MenuAssignment::new(name, Some(profile), text)
}

/// The pages of `assignments` and of the guards, with `fill` in every byte but
/// those that the guards look at.
fn fixture(
    assignments: &[MenuAssignment],
    active: Profile,
    fill: u8,
) -> Result<Configuration, TestError> {
    let mut required = vec![
        Region::new(8, 48)?,
        Region::new(323_584, 323_840)?,
        Region::new(331_776, 332_032)?.offset_by(active.offset())?,
    ];
    required.extend(assignments.iter().map(|item| item.selection().region()));
    let pages = crate::protocol::mcp::regions::pages_holding(&required);
    let regions: Vec<Region> = pages.into_iter().map(Page::region).collect();
    let memory = fixture::filled(&regions, fill)?;
    let memory = changed(&memory, 10, 0)?;
    let memory = changed(&memory, 323_593, active.index())?;
    changed(&memory, 331_776 + active.offset(), 0)
}

/// `memory` with `value` at `address`.
fn changed(memory: &Configuration, address: u32, value: u8) -> Result<Configuration, TestError> {
    let mut memory = memory.clone();
    memory.put(address, &[value])?;
    Ok(memory)
}

/// The same bytes, of another radio.
fn of_another(memory: &Configuration, identity: &Identity) -> Result<Configuration, TestError> {
    let pages = memory.pages().map(|(page, bytes)| (page, bytes.to_vec()));
    Ok(Configuration::from_pages(identity.clone(), pages)?)
}

/// `memory` without the page at `address`.
fn without(memory: &Configuration, address: u32) -> Result<Configuration, TestError> {
    let kept = memory
        .pages()
        .filter(|(page, _)| page.address().as_u32() != address)
        .map(|(page, bytes)| (page, bytes.to_vec()));
    Ok(Configuration::from_pages(identity()?, kept)?)
}

/// The value of `selection` in `memory`.
fn value(
    memory: &Configuration,
    selection: ScopedMenuField<'_>,
) -> Result<DecodedFieldValue, SchemaError> {
    memory.field(&selection.field().descriptor, selection.profile())
}

#[test]
fn assignments_resolve_canonical_names_preserve_text_and_enforce_scope() -> TestResult {
    let text = String::from("  Mixed Case  ");
    let value = MenuAssignment::new("PM.PMNAME2", None, &text)?;
    drop(text);
    assert_eq!(
        value.field().descriptor.name,
        "pm.PmName2",
        "case-insensitive lookup must retain the canonical registry field"
    );
    assert_eq!(
        value.profile(),
        None,
        "a global assignment names no profile"
    );
    assert_eq!(
        value.value(),
        &DecodedFieldValue::Text("  Mixed Case  ".to_owned()),
        "assignments must own exact input text, including edge spaces"
    );
    let beep = assignment("radio.Beep", Profile::Pm5, "off")?;
    assert_eq!(
        beep.value(),
        &DecodedFieldValue::Bool(false),
        "boolean aliases must become typed values"
    );
    assert_eq!(
        beep.profile(),
        Some(Profile::Pm5),
        "the selected profile must remain explicit"
    );
    assert!(
        matches!(
            MenuAssignment::new("radio.Beep", None, "true"),
            Err(MenuUpdateError::Schema(SchemaError::ProfileRequired { .. }))
        ),
        "per-profile fields cannot silently default to PM Off"
    );
    assert!(
        matches!(
            MenuAssignment::new("pm.PmName2", Some(Profile::PmOff), "X"),
            Err(MenuUpdateError::Schema(
                SchemaError::UnexpectedProfile { .. }
            ))
        ),
        "global fields cannot ignore a supplied profile"
    );
    for text in ["A\0B", "12345678901234567"] {
        assert!(
            matches!(
                MenuAssignment::new("pm.PmName2", None, text),
                Err(MenuUpdateError::Value(_))
            ),
            "non-round-tripping or oversized text must fail before a plan exists"
        );
    }
    Ok(())
}

#[test]
fn policies_supplemental_domains_and_unknown_names_fail_without_input_echo() -> TestResult {
    let secret = "unretained-secret-value";
    let unknown = MenuAssignment::new(secret, None, secret);
    let error = unknown.err().ok_or("unregistered field was admitted")?;
    assert!(
        matches!(error, MenuUpdateError::UnknownField),
        "unknown names must have a distinct admission error"
    );
    assert!(
        !format!("{error:?}: {error}").contains(secret),
        "unknown-name diagnostics must not echo potentially sensitive input"
    );
    for (name, policy) in [
        ("radio.PoweronBitmap", MenuWritePolicy::Binary),
        ("radio.TimeZone", MenuWritePolicy::UnresolvedDomain),
        ("dv.DvGatewayModeDvGateway", MenuWritePolicy::OperatingMode),
        ("pm.PmSelect", MenuWritePolicy::OperatingMode),
        ("radio.UsbFunction", MenuWritePolicy::OperatingMode),
    ] {
        let result = MenuAssignment::new(name, Some(Profile::PmOff), secret);
        let error = result
            .err()
            .ok_or("excluded policy admitted an assignment")?;
        assert!(
            matches!(&error, MenuUpdateError::NotOrdinary { policy: actual, .. } if *actual == policy),
            "field policy must reject before parsing its supplied value"
        );
        assert!(
            !format!("{error:?}: {error}").contains(secret),
            "policy rejection must not retain the supplied text"
        );
    }
    let linked = assignment("radio.GroupLink0", Profile::PmOff, "255")?;
    assert_eq!(
        linked.value(),
        &DecodedFieldValue::Unsigned(255),
        "the known not-linked sentinel must remain available"
    );
    for (name, raw) in [
        ("radio.GroupLink0", "30"),
        ("dv.MyCallsignSelectDvGateway", "6"),
    ] {
        assert!(
            matches!(
                MenuAssignment::new(name, Some(Profile::PmOff), raw),
                Err(MenuUpdateError::Policy(MenuWritePolicyError::Schema(
                    SchemaError::Choice {
                        source: ChoiceError::DisallowedValue { .. },
                        ..
                    }
                )))
            ),
            "supplemental semantic domains must apply after storage parsing"
        );
    }
    Ok(())
}

#[test]
fn multiple_groups_and_profiles_merge_shared_bits_without_replacing_guard_page_changes()
-> TestResult {
    let assignments = vec![
        assignment("radio.TxEqualizerFmNfm", Profile::PmOff, "on")?,
        assignment("radio.TxEqualizerDv", Profile::PmOff, "off")?,
        assignment("radio.TxEqualizerFmNfm", Profile::Pm5, "off")?,
        assignment("gps.MyPositionList[0].Altitude", Profile::Pm5, "-500")?,
        MenuAssignment::new("pm.PmName2", None, " HOME ")?,
        assignment(
            "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
            Profile::Pm2,
            "KQ4NIT",
        )?,
    ];
    let snapshot = fixture(&assignments, Profile::Pm2, 0xA5)?;
    let original = snapshot.clone();
    let plan = MenuUpdatePlan::new(&snapshot, assignments.clone())?;
    assert_eq!(
        plan.assignments(),
        assignments,
        "the immutable plan must retain all requested groups and profiles in caller order"
    );
    assert_eq!(
        plan.identity(),
        &identity()?,
        "the plan must retain the complete captured identity"
    );
    let actual_pages: Vec<_> = plan
        .replacements()
        .iter()
        .map(|change| change.page().address().as_u32())
        .collect();
    assert_eq!(
        actual_pages,
        vec![8, 323_584, 328_960, 348_160, 369_920, 370_176],
        "changes and guards must be deduplicated and ordered by canonical page address"
    );
    let preview = Configuration::from_pages(
        identity()?,
        plan.replacements()
            .iter()
            .map(|change| (change.page(), change.replacement().to_vec())),
    )?;
    for requested in &assignments {
        assert_eq!(
            value(&preview, requested.selection())?,
            *requested.value(),
            "every requested typed value must survive merged page planning"
        );
    }
    for change in plan.replacements() {
        assert_eq!(
            change.expected(),
            snapshot.bytes(change.page().region())?,
            "every complete before-image must remain exactly captured"
        );
        if change.page().address().as_u32() == 328_960 {
            for (offset, byte) in change.replacement().iter().enumerate() {
                assert_eq!(
                    *byte,
                    if offset == 37 { 0xA3 } else { 0xA5 },
                    "only the two independently owned equalizer bits may change in this page"
                );
            }
        }
    }
    assert_eq!(
        snapshot, original,
        "plan preparation must not modify any source page or coverage"
    );
    assert_eq!(
        value(&preview, guard_selection(PM_FIELD, None)?)?,
        DecodedFieldValue::Unsigned(2),
        "PM-name writes sharing the control page must preserve its active selector"
    );
    assert_eq!(
        value(
            &preview,
            guard_selection(GATEWAY_FIELD, Some(Profile::Pm2))?
        )?,
        DecodedFieldValue::Unsigned(0),
        "MY1 writes sharing the active Gateway page must preserve Gateway Off"
    );
    Ok(())
}

#[test]
fn exact_identity_format_active_pm_and_gateway_are_independent_guards() -> TestResult {
    let assignments = vec![assignment("radio.Beep", Profile::PmOff, "off")?];
    let baseline = fixture(&assignments, Profile::PmOff, 0)?;
    for firmware in ["1.00", "1.2", "1.02x"] {
        let mut wrong = identity()?;
        wrong.firmware = FirmwareIdentity::new(firmware)?;
        assert!(
            matches!(MenuUpdatePlan::new(&of_another(&baseline, &wrong)?, assignments.clone()), Err(MenuUpdateError::UnsupportedIdentity { actual }) if actual == wrong),
            "firmware admission must match the entire exact identity, not a version prefix or ordering"
        );
    }
    for radio_type in ["J,2,1", "K,2,2", "K,2,1x"] {
        let mut wrong = identity()?;
        wrong.radio_type = RadioType::new(radio_type)?;
        assert!(
            matches!(MenuUpdatePlan::new(&of_another(&baseline, &wrong)?, assignments.clone()), Err(MenuUpdateError::UnsupportedIdentity { actual }) if actual == wrong),
            "every opaque radio-type component must remain exact"
        );
    }
    for actual in [1, 255] {
        assert!(
            matches!(MenuUpdatePlan::new(&changed(&baseline, 10, actual)?, assignments.clone()), Err(MenuUpdateError::MemoryFormat { actual: observed }) if observed == actual),
            "actual captured format must be zero before layout admission"
        );
    }
    for actual in [6, 255] {
        assert!(
            matches!(MenuUpdatePlan::new(&changed(&baseline, 323_593, actual)?, assignments.clone()), Err(MenuUpdateError::PmSelection { actual: observed }) if observed == u64::from(actual)),
            "an unknown active PM must not select a default bank"
        );
    }
    for profile in Profile::ALL {
        let snapshot = fixture(&assignments, profile, 0)?;
        let plan = MenuUpdatePlan::new(&snapshot, assignments.clone())?;
        assert!(
            plan.replacements()
                .iter()
                .any(|change| change.page().address().as_u32() == 331_776 + profile.offset()),
            "each active PM requires its own complete Gateway guard page"
        );
        for raw in [1, 2, 255] {
            let snapshot = changed(&snapshot, 331_776 + profile.offset(), raw)?;
            assert!(
                matches!(MenuUpdatePlan::new(&snapshot, assignments.clone()), Err(MenuUpdateError::GatewayMode { profile: active, actual }) if active == profile && actual == DvGatewayMode::from(raw)),
                "Gateway admission must follow active PM, rejecting Terminal and unknown states"
            );
        }
    }
    Ok(())
}

#[test]
fn missing_whole_pages_empty_requests_and_duplicate_assignments_are_rejected() -> TestResult {
    let requested = assignment("radio.Beep", Profile::PmOff, "on")?;
    let assignments = vec![requested.clone()];
    let snapshot = fixture(&assignments, Profile::PmOff, 0)?;
    for (missing, _) in snapshot.pages() {
        let partial = without(&snapshot, missing.address().as_u32())?;
        assert!(
            matches!(
                MenuUpdatePlan::new(&partial, assignments.clone()),
                Err(MenuUpdateError::Schema(SchemaError::NotRead { .. })
                    | MenuUpdateError::Configuration(ConfigurationError::NotRead(_)))
            ),
            "every changed or guard page must be completely captured; no missing page may be synthesized"
        );
    }
    assert!(
        matches!(
            MenuUpdatePlan::new(&snapshot, Vec::new()),
            Err(MenuUpdateError::EmptyAssignments)
        ),
        "an empty request is not an ordinary update plan"
    );
    for duplicate in [
        requested.clone(),
        assignment("RADIO.BEEP", Profile::PmOff, "off")?,
    ] {
        assert!(
            matches!(
                MenuUpdatePlan::new(&snapshot, vec![requested.clone(), duplicate]),
                Err(MenuUpdateError::DuplicateAssignment {
                    field: "radio.Beep",
                    profile: Some(Profile::PmOff)
                })
            ),
            "a field assigned twice in one profile must be refused regardless of casing or value agreement"
        );
    }
    let rest = without(&snapshot, 8)?;
    let rest = rest.pages().map(|(page, bytes)| (page, bytes.to_vec()));
    let part = (Page::new(Address::new(8)?, 3)?, vec![0; 3]);
    let result = MenuUpdatePlan::new(
        &Configuration::from_pages(identity()?, rest.chain([part]))?,
        assignments,
    );
    assert!(
        matches!(
            result,
            Err(MenuUpdateError::Configuration(ConfigurationError::NotRead(
                _
            )))
        ),
        "a guard is compared as a whole page, so that a part of it is not enough: {result:?}"
    );
    Ok(())
}

#[test]
fn nonempty_noop_plans_retain_all_expected_pages_as_comparisons() -> TestResult {
    let assignments = vec![assignment("radio.Beep", Profile::PmOff, "off")?];
    let snapshot = fixture(&assignments, Profile::PmOff, 0)?;
    let plan = MenuUpdatePlan::new(&snapshot, assignments)?;
    assert_eq!(
        plan.replacements().len(),
        4,
        "a no-op still compares the field page and all three complete guard pages"
    );
    assert!(
        plan.replacements().iter().all(PageReplacement::is_noop),
        "equal desired values must never manufacture a write"
    );
    for change in plan.replacements() {
        assert_eq!(
            change.expected(),
            snapshot.bytes(change.page().region())?,
            "no-op plans must retain complete captured pages, not just decoded values"
        );
    }
    plan.validate_identity(&identity()?)?;
    let mut wrong = identity()?;
    wrong.radio_type = RadioType::new("K,2,2")?;
    assert!(
        matches!(plan.validate_identity(&wrong), Err(MenuUpdateError::IdentityMismatch { expected, actual }) if expected == identity()? && actual == wrong),
        "even a compare-only plan must reject current identity mismatch"
    );
    Ok(())
}

#[test]
fn unknown_current_enum_remains_an_exact_before_image_for_a_supported_replacement() -> TestResult {
    let requested = assignment("radio.MeterType", Profile::PmOff, "1")?;
    let snapshot = fixture(std::slice::from_ref(&requested), Profile::PmOff, 255)?;
    assert_eq!(
        value(&snapshot, requested.selection())?,
        DecodedFieldValue::Unsigned(255),
        "the source must preserve an unknown stored enum without replacing it with a default"
    );
    let plan = MenuUpdatePlan::new(&snapshot, vec![requested.clone()])?;
    let pages = requested.selection().pages();
    let page = *pages.first().ok_or("meter field needs a page")?;
    let change = plan
        .replacements()
        .iter()
        .find(|change| change.page() == page)
        .ok_or("meter page needs a replacement")?;
    let offset = requested
        .field()
        .descriptor
        .address(requested.profile())?
        .as_usize()
        - page.address().as_usize();
    assert_eq!(
        change.expected().get(offset),
        Some(&255),
        "unknown current value must remain part of the immutable whole-page comparison"
    );
    assert_eq!(
        change.replacement().get(offset),
        Some(&1),
        "valid desired choices must be able to replace unknown stored values"
    );
    assert!(
        matches!(
            MenuAssignment::new("radio.MeterType", Some(Profile::PmOff), "255"),
            Err(MenuUpdateError::Value(MenuValueError::Schema(
                SchemaError::Choice {
                    source: ChoiceError::DisallowedValue { value: 255 },
                    ..
                }
            )))
        ),
        "unknown current values must not become admissible desired choices"
    );
    Ok(())
}
