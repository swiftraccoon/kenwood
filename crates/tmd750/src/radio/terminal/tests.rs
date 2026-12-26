//! Tests of the plans for Reflector Terminal: which bytes they change, and that
//! they can be undone.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kenwood_transport::{MockTransport, Transport, TransportError};

use super::*;
use crate::error::McpError;
use crate::memory::configuration::fixture::{filled, identity};
use crate::protocol::mcp::{ACK, Header};
use crate::radio::{Progress, Radio};
use crate::types::{Address, FirmwareIdentity, RadioType};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// The four pages that a plan for `profile` relies on.
fn fixture(
    profile: Profile,
    route: u8,
    before: u8,
    subtype: u8,
) -> Result<Configuration, TestError> {
    let offset = profile.offset();
    let regions = [
        Region::new(8, 48)?,
        Region::new(323_584, 323_840)?,
        Region::new(328_960 + offset, 329_216 + offset)?,
        Region::new(331_776 + offset, 332_032 + offset)?,
    ];
    let mut memory = filled(&regions, 0xA5)?;
    for (address, value) in [
        (10, 0),
        (323_593, profile.index()),
        (329_031 + offset, 0),
        (329_037 + offset, route),
        (331_776 + offset, before),
        (331_778 + offset, subtype),
    ] {
        memory.put(address, &[value])?;
    }
    Ok(memory)
}

const GATEWAY_PAGE_BASE: u32 = 333_824;
const GATEWAY_CALLSIGN_OFFSET: u32 = 0x41;
const GATEWAY_REPEATER_SERVER_OFFSET: u32 = 0x49;

/// [`fixture`] with the page of the Gateway callsign and repeater server.
fn gateway_fixture(
    profile: Profile,
    route: u8,
    before: u8,
    subtype: u8,
    callsign: &str,
    server: &str,
) -> Result<Configuration, TestError> {
    let guards = fixture(profile, route, before, subtype)?;
    let guards = guards.pages().map(|(page, bytes)| (page, bytes.to_vec()));
    let start = GATEWAY_PAGE_BASE + profile.offset();
    let texts = (Page::new(Address::new(start)?, 256)?, vec![0xA5; 256]);
    let mut memory = Configuration::from_pages(identity()?, guards.chain([texts]))?;
    memory.put(start + GATEWAY_CALLSIGN_OFFSET, &padded(callsign, 8))?;
    memory.put(start + GATEWAY_REPEATER_SERVER_OFFSET, &padded(server, 64))?;
    Ok(memory)
}

/// `text` as the memory holds it in a field of `len` bytes.
fn padded(text: &str, len: usize) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(len, 0);
    bytes
}

/// `memory` without the page at `address`.
fn without(memory: &Configuration, address: u32) -> Result<Configuration, TestError> {
    let kept = memory
        .pages()
        .filter(|(page, _)| page.address().as_u32() != address)
        .map(|(page, bytes)| (page, bytes.to_vec()));
    Ok(Configuration::from_pages(identity()?, kept)?)
}

fn entry_plan() -> Result<TerminalPlan, TestError> {
    Ok(TerminalPlan::new(
        &fixture(Profile::PmOff, 1, 0, 1)?,
        TerminalTarget::ReflectorTerminal,
    )?)
}

#[test]
fn every_profile_and_route_keep_the_guards_and_change_only_gateway_and_subtype() -> TestResult {
    for profile in Profile::ALL {
        for (raw_route, route) in [
            (0, TerminalGatewayRoute::MainUnit),
            (1, TerminalGatewayRoute::ControlPanel),
            (2, TerminalGatewayRoute::Bluetooth),
        ] {
            let snapshot = fixture(profile, raw_route, 0, 1)?;
            let original = snapshot.clone();
            let plan = TerminalPlan::new(&snapshot, TerminalTarget::ReflectorTerminal)?;
            assert_eq!(plan.identity(), &identity()?);
            assert_eq!(plan.profile(), profile);
            assert_eq!(plan.route(), route);
            assert_eq!(plan.before(), DvGatewayMode::Off);
            assert_eq!(plan.target(), TerminalTarget::ReflectorTerminal);
            assert_eq!(plan.replacements().len(), 4);
            assert_eq!(
                snapshot, original,
                "planning must not mutate captured pages"
            );
            for replacement in plan.replacements() {
                assert_eq!(
                    snapshot.bytes(replacement.page().region())?,
                    replacement.expected()
                );
                assert_eq!(replacement.replacement().len(), replacement.page().len());
            }
            let base = 331_776 + profile.offset();
            assert_eq!(changed_bytes(&plan)?, [(base, 0, 2), (base + 2, 1, 0)]);
        }
    }
    Ok(())
}

fn changed_bytes(plan: &TerminalPlan) -> Result<Vec<(u32, u8, u8)>, TestError> {
    let mut changed = Vec::new();
    for replacement in plan.replacements() {
        for (offset, (before, after)) in replacement
            .expected()
            .iter()
            .zip(replacement.replacement())
            .enumerate()
        {
            if before != after {
                changed.push((
                    replacement.page().address().as_u32() + u32::try_from(offset)?,
                    *before,
                    *after,
                ));
            }
        }
    }
    Ok(changed)
}

#[test]
fn selected_route_entry_changes_only_route_gateway_and_subtype_in_every_pm() -> TestResult {
    let routes = [
        (0, TerminalGatewayRoute::MainUnit),
        (1, TerminalGatewayRoute::ControlPanel),
        (2, TerminalGatewayRoute::Bluetooth),
    ];
    for profile in Profile::ALL {
        let offset = profile.offset();
        for (before_raw, before) in routes {
            for (target_raw, target) in routes {
                let snapshot = fixture(profile, before_raw, 0, 1)?;
                let original = snapshot.clone();
                let plan = TerminalPlan::for_route(&snapshot, target)?;
                assert_eq!(plan.route(), before);
                assert_eq!(plan.target_route(), target);
                assert_eq!(plan.replacements().len(), 4);
                assert_eq!(snapshot, original, "planning cannot alter its source");
                for page in plan.replacements() {
                    assert_eq!(snapshot.bytes(page.page().region())?, page.expected());
                    assert_eq!(page.replacement().len(), page.page().len());
                }
                let mut expected = Vec::new();
                if before_raw != target_raw {
                    expected.push((329_037 + offset, before_raw, target_raw));
                }
                expected.extend([(331_776 + offset, 0, 2), (331_778 + offset, 1, 0)]);
                assert_eq!(changed_bytes(&plan)?, expected);
            }
        }
    }
    Ok(())
}

#[test]
fn selected_route_exact_restoration_roundtrips_all_modes_subtypes_and_pms() -> TestResult {
    for profile in Profile::ALL {
        for before_route in 0..3 {
            for destination in [
                TerminalGatewayRoute::MainUnit,
                TerminalGatewayRoute::ControlPanel,
                TerminalGatewayRoute::Bluetooth,
            ] {
                for (gateway, subtype) in [(0, 0), (0, 1), (2, 0)] {
                    let snapshot = fixture(profile, before_route, gateway, subtype)?;
                    let forward = TerminalPlan::for_route(&snapshot, destination)?;
                    let reverse = forward.restoration()?;
                    assert_eq!(reverse.route(), forward.target_route());
                    assert_eq!(reverse.target_route(), forward.route());
                    assert_eq!(reverse.profile(), forward.profile());
                    assert_eq!(reverse.replacements().len(), forward.replacements().len());
                    for (original, restored) in
                        forward.replacements().iter().zip(reverse.replacements())
                    {
                        assert_eq!(original.page(), restored.page());
                        assert_eq!(original.expected(), restored.replacement());
                        assert_eq!(original.replacement(), restored.expected());
                    }
                    assert_eq!(reverse.restoration()?, forward);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn selected_satisfied_route_keeps_all_guards_without_writes() -> TestResult {
    for profile in Profile::ALL {
        for (raw, route) in [
            (0, TerminalGatewayRoute::MainUnit),
            (1, TerminalGatewayRoute::ControlPanel),
            (2, TerminalGatewayRoute::Bluetooth),
        ] {
            let plan = TerminalPlan::for_route(&fixture(profile, raw, 2, 0)?, route)?;
            assert_eq!(plan.replacements().len(), 4);
            assert!(plan.replacements().iter().all(PageReplacement::is_noop));
            assert_eq!(plan.restoration()?, plan);
        }
    }
    Ok(())
}

#[test]
fn selected_route_never_replaces_an_unknown_captured_route_with_a_default() -> TestResult {
    for profile in Profile::ALL {
        for raw in [3, 255] {
            let result = TerminalPlan::for_route(
                &fixture(profile, raw, 0, 0)?,
                TerminalGatewayRoute::Bluetooth,
            );
            assert!(
                matches!(result, Err(TerminalPlanError::GuardValue { field: ROUTE_FIELD, actual }) if actual == u64::from(raw))
            );
        }
    }
    Ok(())
}

#[test]
fn required_capture_pages_are_exact_canonical_unique_and_cover_every_pm() -> TestResult {
    let pages = TerminalPlan::required_pages()?;
    let observed: Vec<_> = pages
        .iter()
        .map(|page| (page.address().as_u32(), page.len()))
        .collect();
    let mut expected = vec![(8, 40), (323_584, 256)];
    let gateway = TerminalGatewayIdentity::new("W1AW   Z", "gw.example.com")?;
    for profile in Profile::ALL {
        let offset = profile.offset();
        expected.extend([
            (328_960 + offset, 256),
            (331_776 + offset, 256),
            (GATEWAY_PAGE_BASE + offset, 256),
        ]);
        let plan =
            TerminalPlan::for_route(&fixture(profile, 0, 0, 1)?, TerminalGatewayRoute::Bluetooth)?;
        assert!(
            plan.replacements()
                .iter()
                .all(|page| pages.contains(&page.page()))
        );
        let plan = TerminalPlan::with_gateway(
            &gateway_fixture(profile, 0, 0, 1, "OLD     ", "old.example.com")?,
            TerminalGatewayRoute::Bluetooth,
            &gateway,
        )?;
        assert!(
            plan.replacements()
                .iter()
                .all(|page| pages.contains(&page.page()))
        );
    }
    assert_eq!(observed, expected);
    let captured = pages.into_iter().map(|page| (page, vec![0; page.len()]));
    let _separate = Configuration::from_pages(identity()?, captured)?;
    Ok(())
}

#[test]
fn gateway_identity_validates_text_through_registry_fields() -> TestResult {
    let valid = TerminalGatewayIdentity::new("W1AW   Z", "gw.example.com:1234/Path-1")?;
    assert_eq!(valid.callsign(), "W1AW   Z");
    assert_eq!(valid.repeater_server(), "gw.example.com:1234/Path-1");
    for callsign in ["", "        ", "W1AW   z", "W1AW   !", "W1AW   Z1", "é"] {
        assert!(
            matches!(
                TerminalGatewayIdentity::new(callsign, "gw.example.com"),
                Err(TerminalPlanError::InvalidGatewayCallsign { field })
                    if field == GATEWAY_CALLSIGN_FIELD
            ),
            "callsign {callsign:?} must be rejected"
        );
    }
    for server in [
        String::new(),
        " ".to_owned(),
        "a".repeat(65),
        "gw.example.com\n".to_owned(),
        "gw.example.com\t".to_owned(),
        "gw.example.com/é".to_owned(),
    ] {
        assert!(
            matches!(
                TerminalGatewayIdentity::new("W1AW   Z", &server),
                Err(TerminalPlanError::InvalidGatewayRepeaterServer { field })
                    if field == GATEWAY_REPEATER_SERVER_FIELD
            ),
            "server {server:?} must be rejected"
        );
    }
    Ok(())
}

#[test]
fn with_gateway_changes_only_route_gateway_subtype_callsign_and_server() -> TestResult {
    let gateway = TerminalGatewayIdentity::new("W1AW   Z", "gw.example.com")?;
    for profile in Profile::ALL {
        let offset = profile.offset();
        let snapshot = gateway_fixture(profile, 1, 0, 1, "OLD     ", "old.example.com")?;
        let original = snapshot.clone();
        let plan =
            TerminalPlan::with_gateway(&snapshot, TerminalGatewayRoute::Bluetooth, &gateway)?;
        assert_eq!(plan.target(), TerminalTarget::ReflectorTerminal);
        assert_eq!(plan.route(), TerminalGatewayRoute::ControlPanel);
        assert_eq!(plan.target_route(), TerminalGatewayRoute::Bluetooth);
        assert_eq!(plan.replacements().len(), 5);
        assert_eq!(snapshot, original, "planning cannot alter its source");
        let gateway_page = Page::new(Address::new(GATEWAY_PAGE_BASE + offset)?, 256)?;
        let replacement = plan
            .replacements()
            .iter()
            .find(|page| page.page() == gateway_page)
            .ok_or("gateway page replacement required")?;
        assert_eq!(
            replacement.expected().get(0x41..0x49),
            Some(&b"OLD     "[..])
        );
        assert_eq!(
            replacement.replacement().get(0x41..0x49),
            Some(&b"W1AW   Z"[..])
        );
        let old_server = padded("old.example.com", 64);
        let new_server = padded("gw.example.com", 64);
        assert_eq!(
            replacement.expected().get(0x49..0x89),
            Some(&old_server[..])
        );
        assert_eq!(
            replacement.replacement().get(0x49..0x89),
            Some(&new_server[..])
        );
        let changed: Vec<_> = changed_bytes(&plan)?
            .into_iter()
            .filter(|(address, _, _)| {
                !(GATEWAY_PAGE_BASE + offset..GATEWAY_PAGE_BASE + offset + 256).contains(address)
            })
            .collect();
        assert_eq!(
            changed,
            [
                (329_037 + offset, 1, 2),
                (331_776 + offset, 0, 2),
                (331_778 + offset, 1, 0),
            ]
        );
        let reverse = plan.restoration()?;
        assert_eq!(reverse.replacements().len(), 5);
        let restored = reverse
            .replacements()
            .iter()
            .find(|page| page.page() == gateway_page)
            .ok_or("gateway page restoration required")?;
        assert_eq!(restored.expected().get(0x41..0x49), Some(&b"W1AW   Z"[..]));
        assert_eq!(
            restored.replacement().get(0x41..0x49),
            Some(&b"OLD     "[..])
        );
        assert_eq!(restored.expected().get(0x49..0x89), Some(&new_server[..]));
        assert_eq!(
            restored.replacement().get(0x49..0x89),
            Some(&old_server[..])
        );
    }
    Ok(())
}

#[test]
fn with_gateway_requires_gateway_text_page_coverage() -> TestResult {
    let gateway = TerminalGatewayIdentity::new("W1AW   Z", "gw.example.com")?;
    for profile in Profile::ALL {
        let offset = profile.offset();
        let result = TerminalPlan::with_gateway(
            &fixture(profile, 1, 0, 1)?,
            TerminalGatewayRoute::ControlPanel,
            &gateway,
        );
        assert!(matches!(
            result,
            Err(TerminalPlanError::Configuration(ConfigurationError::NotRead(missing)))
                if missing.region.start() == GATEWAY_PAGE_BASE + offset
        ));
    }
    Ok(())
}

#[test]
fn satisfied_gateway_plan_keeps_all_guards_without_writes() -> TestResult {
    let gateway = TerminalGatewayIdentity::new("W1AW   Z", "gw.example.com")?;
    let snapshot = gateway_fixture(Profile::Pm4, 2, 2, 0, "W1AW   Z", "gw.example.com")?;
    let plan = TerminalPlan::with_gateway(&snapshot, TerminalGatewayRoute::Bluetooth, &gateway)?;
    assert_eq!(plan.replacements().len(), 5);
    assert!(plan.replacements().iter().all(PageReplacement::is_noop));
    assert_eq!(plan.restoration()?, plan);
    Ok(())
}

#[test]
fn direct_off_preserves_subtype_and_satisfied_targets_keep_all_noop_guards() -> TestResult {
    for (before, subtype, target) in [
        (0, 0, TerminalTarget::Off),
        (0, 1, TerminalTarget::Off),
        (2, 0, TerminalTarget::ReflectorTerminal),
    ] {
        let plan = TerminalPlan::new(&fixture(Profile::PmOff, 1, before, subtype)?, target)?;
        assert_eq!(plan.replacements().len(), 4);
        assert!(plan.replacements().iter().all(PageReplacement::is_noop));
    }
    let plan = TerminalPlan::new(&fixture(Profile::Pm5, 2, 2, 0)?, TerminalTarget::Off)?;
    let changed = plan
        .replacements()
        .iter()
        .filter(|page| !page.is_noop())
        .collect::<Vec<_>>();
    assert_eq!(changed.len(), 1);
    let page = changed.first().ok_or("one changed Gateway page required")?;
    assert_eq!(page.expected().first(), Some(&2));
    assert_eq!(page.replacement().first(), Some(&0));
    assert_eq!(page.expected().get(1..), page.replacement().get(1..));
    Ok(())
}

#[test]
fn exact_reverse_restores_original_off_subtype_and_inverts_every_full_image() -> TestResult {
    let forward = entry_plan()?;
    let reverse = forward.restoration()?;
    assert_eq!(reverse.identity(), forward.identity());
    assert_eq!(reverse.profile(), forward.profile());
    assert_eq!(reverse.route(), forward.route());
    assert_eq!(reverse.before(), DvGatewayMode::Terminal);
    assert_eq!(reverse.target(), TerminalTarget::Off);
    for (original, restoration) in forward.replacements().iter().zip(reverse.replacements()) {
        assert_eq!(original.page(), restoration.page());
        assert_eq!(original.expected(), restoration.replacement());
        assert_eq!(original.replacement(), restoration.expected());
    }
    assert_eq!(
        reverse.restoration()?,
        forward,
        "reversing twice retains exact bytes and intent"
    );
    Ok(())
}

#[test]
fn restoration_revalidates_complete_unique_expected_guards() -> TestResult {
    let original = entry_plan()?;
    for omitted in 0..original.replacements().len() {
        let mut incomplete = original.clone();
        let removed = incomplete.replacements.remove(omitted);
        assert!(
            matches!(incomplete.restoration(), Err(TerminalPlanError::Schema(SchemaError::NotRead { source, .. })) if removed.page().region().contains_region(source.region))
        );
    }
    let mut duplicate = original.clone();
    let repeated = original
        .replacements()
        .first()
        .ok_or("format guard required")?;
    duplicate.replacements.push(repeated.clone());
    assert!(matches!(
        duplicate.restoration(),
        Err(TerminalPlanError::Configuration(ConfigurationError::PageOverlap { page }))
            if page == repeated.page()
    ));
    Ok(())
}

#[test]
fn identities_domains_and_all_missing_guard_pages_are_typed_refusals() -> TestResult {
    let snapshot = fixture(Profile::PmOff, 1, 0, 1)?;
    for (firmware, radio_type) in [("1.00", "K,2,1"), ("1.01", "K,2,1"), ("1.02", "J,2,1")] {
        let mut supplied = identity()?;
        supplied.firmware = FirmwareIdentity::new(firmware)?;
        supplied.radio_type = RadioType::new(radio_type)?;
        let pages = snapshot.pages().map(|(page, bytes)| (page, bytes.to_vec()));
        let other = Configuration::from_pages(supplied.clone(), pages)?;
        assert!(
            matches!(TerminalPlan::new(&other, TerminalTarget::Off), Err(TerminalPlanError::UnsupportedIdentity { actual }) if actual == supplied)
        );
    }
    for (address, values, name) in [
        (323_593, &[6, 255][..], PM_FIELD),
        (329_031, &[1, 255][..], USB_FIELD),
        (329_037, &[3, 255][..], ROUTE_FIELD),
        (331_776, &[1, 3, 255][..], GATEWAY_FIELD),
        (331_778, &[2, 255][..], SUBTYPE_FIELD),
    ] {
        for &value in values {
            let mut altered = snapshot.clone();
            altered.put(address, &[value])?;
            assert!(
                matches!(TerminalPlan::new(&altered, TerminalTarget::Off), Err(TerminalPlanError::GuardValue { field, actual }) if field == name && actual == u64::from(value))
            );
        }
    }
    assert!(matches!(
        TerminalPlan::new(&fixture(Profile::PmOff, 1, 2, 1)?, TerminalTarget::Off),
        Err(TerminalPlanError::GuardValue {
            field: SUBTYPE_FIELD,
            actual: 1
        })
    ));
    let mut altered = snapshot.clone();
    altered.put(10, &[1])?;
    assert!(matches!(
        TerminalPlan::new(&altered, TerminalTarget::Off),
        Err(TerminalPlanError::MemoryFormat { actual: 1 })
    ));
    for (page, _) in snapshot.pages() {
        let incomplete = without(&snapshot, page.address().as_u32())?;
        assert!(
            matches!(TerminalPlan::new(&incomplete, TerminalTarget::Off), Err(TerminalPlanError::Schema(SchemaError::NotRead { source, .. })) if page.region().contains_region(source.region))
        );
    }
    Ok(())
}

fn ready(firmware: &str) -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", format!("FV {firmware}\r").as_bytes());
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    mock
}

fn frame(page: Page, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Header::write_request(page).to_vec();
    frame.extend_from_slice(bytes);
    frame
}

fn read(mock: &mut MockTransport, page: Page, bytes: &[u8]) {
    mock.expect(&Header::read_request(page), frame(page, bytes));
    mock.expect(&[ACK], &[ACK]);
}

fn preflight(mock: &mut MockTransport, plan: &TerminalPlan) {
    for replacement in plan.replacements() {
        read(mock, replacement.page(), replacement.expected());
    }
}

struct IntentTransport {
    mock: MockTransport,
    intents: Arc<AtomicUsize>,
    writes: usize,
}

impl Transport for IntentTransport {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        if matches!(bytes.first(), Some(b'W' | b'Z')) {
            self.writes += 1;
            assert_eq!(
                self.intents.load(Ordering::Relaxed),
                self.writes,
                "a journaled intent must precede each write, and one half changes on a page"
            );
        }
        self.mock.write(bytes).await
    }
    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        self.mock.read(bytes).await
    }
    async fn close(&mut self) -> Result<(), TransportError> {
        self.mock.close().await
    }
}

#[tokio::test]
async fn both_directions_use_all_guard_comparisons_intent_readback_and_retired_exit() -> TestResult
{
    let selected = TerminalPlan::for_route(
        &fixture(Profile::PmOff, 1, 0, 1)?,
        TerminalGatewayRoute::Bluetooth,
    )?;
    exercise_exchange_directions(&entry_plan()?, 1).await?;
    exercise_exchange_directions(&selected, 2).await
}

async fn exercise_exchange_directions(forward: &TerminalPlan, changed_pages: usize) -> TestResult {
    for plan in [forward, &forward.restoration()?] {
        let mut mock = ready("1.02");
        preflight(&mut mock, plan);
        for replacement in plan.replacements().iter().filter(|page| !page.is_noop()) {
            for request in replacement.requests() {
                mock.expect(request, &[ACK]);
            }
            read(&mut mock, replacement.page(), replacement.replacement());
        }
        mock.expect(b"E", &[ACK]);
        let intents = Arc::new(AtomicUsize::new(0));
        let mut radio = Radio::new(IntentTransport {
            mock,
            intents: Arc::clone(&intents),
            writes: 0,
        });
        let mut session = radio.enter_mcp().await?;
        let mut progress = Vec::new();
        let report = session
            .compare_exchange_terminal(
                plan,
                |_| {
                    let _previous = intents.fetch_add(1, Ordering::Relaxed);
                    async { Ok(()) }
                },
                |value| {
                    progress.push(value);
                    async {}
                },
            )
            .await?;
        assert_eq!(
            report.compared_pages,
            plan.replacements()
                .iter()
                .map(PageReplacement::page)
                .collect::<Vec<_>>()
        );
        assert_eq!(report.verified_pages.len(), changed_pages);
        assert_eq!(report.unchanged_pages.len(), 4 - changed_pages);
        assert_eq!(
            progress,
            (1..=4)
                .map(|done| Progress { done, total: 4 })
                .collect::<Vec<_>>()
        );
        assert_eq!(session.journal().possibly_written, report.verified_pages);
        assert_eq!(session.journal().verified, report.verified_pages);
        session.exit().await?;
        assert!(matches!(
            radio.identify().await,
            Err(Error::Mcp(McpError::ConnectionRetired))
        ));
        radio.into_transport().mock.assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn late_guard_conflict_prevents_writes_including_exact_restoration() -> TestResult {
    let forward = entry_plan()?;
    for plan in [&forward, &forward.restoration()?] {
        let mut mock = ready("1.02");
        for (index, replacement) in plan.replacements().iter().enumerate() {
            let mut bytes = replacement.expected().to_vec();
            if index == 3 {
                *bytes.last_mut().ok_or("complete target page required")? ^= 1;
            }
            read(&mut mock, replacement.page(), &bytes);
        }
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let mut callbacks = 0;
        let result = session
            .compare_exchange_terminal(
                plan,
                |_| {
                    callbacks += 1;
                    async { Ok(()) }
                },
                |_| async {},
            )
            .await;
        assert!(
            matches!(result, Err(TerminalPlanError::Operation(Error::Mcp(McpError::Interrupted { source, .. }))) if matches!(*source, Error::Mcp(McpError::CompareMismatch { offset: 255, .. })))
        );
        assert_eq!(callbacks, 0);
        assert_eq!(session.journal().possibly_written, []);
        assert!(session.is_ready());
        session.exit().await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn identity_and_write_target_gates_fail_before_any_page_traffic() -> TestResult {
    let plan = entry_plan()?;
    for firmware in ["1.00", "1.01"] {
        let mut mock = ready(firmware);
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        assert!(matches!(
            session
                .compare_exchange_terminal(&plan, |_| async { Ok(()) }, |_| async {})
                .await,
            Err(TerminalPlanError::IdentityMismatch { .. })
        ));
        session.exit().await?;
        radio.into_transport().assert_complete();
    }
    let mut mock = ready("1.00");
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    assert!(matches!(
        session
            .compare_exchange_pages(plan.replacements(), |_| async { Ok(()) }, |_| async {})
            .await,
        Err(Error::UnsupportedWriteTarget { .. })
    ));
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn failed_journal_callback_sends_no_write_and_preserves_ready_exit() -> TestResult {
    let plan = entry_plan()?;
    let mut mock = ready("1.02");
    preflight(&mut mock, &plan);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let result = session
        .compare_exchange_terminal(
            &plan,
            |_| async { Err(io::Error::other("intent sync failed")) },
            |_| async {},
        )
        .await;
    assert!(
        matches!(result, Err(TerminalPlanError::Operation(Error::Mcp(McpError::Interrupted { source, .. }))) if matches!(*source, Error::Mcp(McpError::IntentJournal { .. })))
    );
    assert_eq!(session.journal().possibly_written, []);
    assert!(session.is_ready());
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn satisfied_terminal_plan_compares_all_guards_without_intent_or_writes() -> TestResult {
    let plan = TerminalPlan::new(
        &fixture(Profile::Pm4, 2, 2, 0)?,
        TerminalTarget::ReflectorTerminal,
    )?;
    let mut mock = ready("1.02");
    preflight(&mut mock, &plan);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut callbacks = 0;
    let report = session
        .compare_exchange_terminal(
            &plan,
            |_| {
                callbacks += 1;
                async { Ok(()) }
            },
            |_| async {},
        )
        .await?;
    assert_eq!(callbacks, 0);
    assert_eq!(report.compared_pages.len(), 4);
    assert_eq!(report.unchanged_pages, report.compared_pages);
    assert_eq!(report.verified_pages, []);
    assert_eq!(session.journal().possibly_written, []);
    assert_eq!(session.journal().verified, []);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_falls_silent_retains_debt_and_forbids_readback_exit_and_retry() -> TestResult
{
    let plan = entry_plan()?;
    let changed = plan
        .replacements()
        .iter()
        .find(|page| !page.is_noop())
        .ok_or("one changed page required")?;
    let mut mock = ready("1.02");
    preflight(&mut mock, &plan);
    let requests = changed.requests();
    let [write] = requests.as_slice() else {
        return Err("one half of the page must change".into());
    };
    mock.expect_hang(write);
    for _ in 0..3 {
        mock.expect_hang(&[ACK]);
    }
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let result = session
        .compare_exchange_terminal(&plan, |_| async { Ok(()) }, |_| async {})
        .await;
    assert!(matches!(
        result,
        Err(TerminalPlanError::Operation(Error::Mcp(
            McpError::Interrupted {
                possibly_written: 1,
                verified: 0,
                ..
            }
        )))
    ));
    assert_eq!(session.journal().possibly_written, [changed.page()]);
    assert_eq!(session.journal().verified, []);
    assert!(!session.is_ready());
    assert!(matches!(
        session
            .compare_exchange_terminal(&plan, |_| async { Ok(()) }, |_| async {})
            .await,
        Err(TerminalPlanError::Operation(Error::Mcp(
            McpError::RecoveryRequired
        )))
    ));
    assert!(matches!(
        session.exit().await,
        Err(Error::Mcp(McpError::RecoveryRequired))
    ));
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn complete_readback_mismatch_retains_debt_but_permits_clean_exit() -> TestResult {
    let plan = entry_plan()?;
    let changed = plan
        .replacements()
        .iter()
        .find(|page| !page.is_noop())
        .ok_or("one changed page required")?;
    let mut actual = changed.replacement().to_vec();
    *actual.last_mut().ok_or("complete destination required")? ^= 1;
    let mut mock = ready("1.02");
    preflight(&mut mock, &plan);
    let again = PageReplacement::new(changed.page(), &actual, changed.replacement())?;
    for request in [changed.requests(), again.requests()] {
        for half in request {
            mock.expect(half, &[ACK]);
        }
        read(&mut mock, changed.page(), &actual);
    }
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let result = session
        .compare_exchange_terminal(&plan, |_| async { Ok(()) }, |_| async {})
        .await;
    assert!(
        matches!(result, Err(TerminalPlanError::Operation(Error::Mcp(McpError::Interrupted { possibly_written: 1, verified: 0, source, .. }))) if matches!(*source, Error::Mcp(McpError::VerifyMismatch { offset: 255, .. })))
    );
    assert_eq!(session.journal().possibly_written, [changed.page()]);
    assert_eq!(session.journal().verified, []);
    assert!(session.is_ready());
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}
