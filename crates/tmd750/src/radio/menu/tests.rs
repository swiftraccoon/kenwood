//! Tests of the fields, the order of the pages and the traffic, with synthetic
//! transports.

use std::cell::Cell;
use std::collections::BTreeSet;

use super::*;
use crate::error::{Error, McpError};
use crate::memory::configuration::fixture;
use crate::memory::{
    Configuration, FieldDescriptor, MCP_D750_MENU_FIELDS, MenuValueError, NotRead, PatchPlanner,
    PatchSet, menu_field,
};
use crate::protocol::mcp::{ACK, Header, PagePatch};
use crate::radio::programming::PageReplacement;
use crate::radio::{Progress, Radio};
use crate::types::{Address, PROFILE_STRIDE};
use kenwood_schema::{ChoiceError, CodecSpec, DecodedFieldValue, Endian, FieldCodec, FieldValue};
use kenwood_transport::MockTransport;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

fn field(name: &str) -> Result<&'static MenuField, TestError> {
    menu_field(name).ok_or_else(|| format!("missing registry field {name}").into())
}

fn page(address: u32, len: usize) -> Result<Page, TestError> {
    Ok(Page::new(Address::new(address)?, len)?)
}

/// What was read of a radio: these pages, with these bytes.
fn memory(pages: Vec<(Page, Vec<u8>)>) -> Result<Configuration, TestError> {
    Ok(Configuration::from_pages(fixture::identity()?, pages)?)
}

/// The value of `selection` in `memory`.
fn value(
    memory: &Configuration,
    selection: ScopedMenuField<'_>,
) -> Result<DecodedFieldValue, SchemaError> {
    memory.field(&selection.field().descriptor, selection.profile())
}

/// `memory` after `patches`.
fn patched(memory: &Configuration, patches: &PatchSet) -> Result<Configuration, TestError> {
    let mut changed = memory.clone();
    patches.apply(&mut changed)?;
    Ok(changed)
}

/// What `patches` do to each page that they name, a page that stays as it is
/// included.
fn exchanges(
    memory: &Configuration,
    patches: &PatchSet,
) -> Result<Vec<PageReplacement>, TestError> {
    let pages = patches.pages().iter().map(PagePatch::page);
    Ok(memory.guarded_replacements(&patched(memory, patches)?, pages)?)
}

const fn cross_page_field(base: u32, stride: Option<u32>) -> MenuField {
    MenuField {
        menu: "test",
        enum_type: None,
        descriptor: FieldDescriptor {
            name: "test.CrossPage",
            base,
            stride,
            codec: FieldCodec::constant(CodecSpec::Unsigned {
                width: 4,
                endian: Endian::Little,
                min: 0,
                max: 0xFFFF_FFFF,
            }),
        },
        options: &[],
        allowed_values: &[],
        storage_transform: None,
        is_blob: false,
    }
}

fn entry_mock() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    mock
}

fn queue_read(mock: &mut MockTransport, page: Page, bytes: &[u8]) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(bytes);
    mock.expect(&Header::read_request(page), reply);
    mock.expect(&[ACK], &[ACK]);
}

fn queue_verified_write(mock: &mut MockTransport, replacement: &PageReplacement) {
    for request in replacement.requests() {
        mock.expect(request, &[ACK]);
    }
    queue_read(mock, replacement.page(), replacement.replacement());
}

#[test]
fn a_field_needs_a_profile_exactly_when_each_has_its_own_value() -> TestResult {
    let canonical: BTreeSet<_> = regions::menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .map(|page| (page.address().as_u32(), page.len()))
        .collect();
    for field in MCP_D750_MENU_FIELDS.iter().filter(|field| !field.is_blob) {
        let scopes = if field.descriptor.is_per_profile() {
            assert!(
                matches!(
                    ScopedMenuField::new(field, None),
                    Err(SchemaError::ProfileRequired { .. })
                ),
                "{} must not default to PM Off",
                field.descriptor.name
            );
            Profile::ALL.map(Some).to_vec()
        } else {
            assert!(
                matches!(
                    ScopedMenuField::new(field, Some(Profile::PmOff)),
                    Err(SchemaError::UnexpectedProfile { .. })
                ),
                "{} must reject an irrelevant profile",
                field.descriptor.name
            );
            vec![None]
        };
        for profile in scopes {
            let selection = ScopedMenuField::new(field, profile)?;
            assert_eq!(
                selection.field(),
                field,
                "scope must retain the exact descriptor"
            );
            assert_eq!(
                selection.profile(),
                profile,
                "scope must retain the profile"
            );
            let pages = selection.pages();
            let first = pages.first().ok_or("scalar field must occupy a page")?;
            let last = pages.last().ok_or("scalar field must occupy a page")?;
            let start = field.descriptor.address(profile)?;
            let end = start.as_usize() + field.descriptor.codec.encoded_len();
            assert!(
                first.region().contains(start),
                "{} first page must cover its start",
                field.descriptor.name
            );
            assert!(
                usize::try_from(last.region().end())? >= end,
                "{} last page must cover its complete codec",
                field.descriptor.name
            );
            for page in &pages {
                assert!(
                    canonical.contains(&(page.address().as_u32(), page.len())),
                    "{} must resolve only complete transfer units",
                    field.descriptor.name
                );
            }
            for pair in pages.windows(2) {
                let [left, right] = pair else {
                    return Err("page windows must contain two entries".into());
                };
                assert_eq!(
                    left.region().end(),
                    right.address().as_u32(),
                    "field coverage must contain no unread gap"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn each_profile_has_its_own_picture_pages() -> TestResult {
    let bitmap = field("radio.PoweronBitmap")?;
    for profile in Profile::ALL {
        let pages = ScopedMenuField::new(bitmap, Some(profile))?.pages();
        assert_eq!(
            pages.len(),
            1_000,
            "each profile's picture field has 256,000 bytes"
        );
        let start = 393_216 + u32::from(profile.index()) * 256_000;
        for (index, page) in pages.iter().enumerate() {
            assert_eq!(
                page.address().as_u32(),
                start + u32::try_from(index)? * 256,
                "a picture's pages must stay in their profile and in transfer order"
            );
            assert_eq!(page.len(), 256, "bitmap transfer units are full pages");
            assert_eq!(
                regions::is_writable_page(*page),
                index < 600,
                "only the pages that hold the picture are writable"
            );
        }
    }
    Ok(())
}

#[test]
fn a_value_on_two_pages_needs_both() -> TestResult {
    let first = page(327_936, 256)?;
    let second = page(328_192, 256)?;
    let field = cross_page_field(328_190, Some(PROFILE_STRIDE));
    let selection = ScopedMenuField::new(&field, Some(Profile::PmOff))?;
    let source = NotRead {
        region: Region::new(328_190, 328_194)?,
    };
    assert_eq!(
        value(&memory(vec![(first, vec![0; 256])])?, selection),
        Err(SchemaError::NotRead {
            field: "test.CrossPage",
            source,
        }),
        "the second page was not read"
    );
    let both = memory(vec![(second, vec![2; 256]), (first, vec![1; 256])])?;
    assert_eq!(
        value(&both, selection)?,
        DecodedFieldValue::Unsigned(0x0202_0101),
        "a scalar spanning two pages must decode in storage byte order"
    );
    Ok(())
}

#[test]
fn planning_preserves_shared_bits_unrelated_pages_and_immutable_source() -> TestResult {
    let profile = Some(Profile::PmOff);
    let fm = field("radio.TxEqualizerFmNfm")?;
    let dv = field("radio.TxEqualizerDv")?;
    let selected = ScopedMenuField::new(fm, profile)?;
    let pages = selected.pages();
    let target = *pages.first().ok_or("equalizer must occupy a page")?;
    let other = page(8, 40)?;
    let snapshot = memory(vec![
        (target, vec![0xA5; target.len()]),
        (other, vec![0x5A; other.len()]),
    ])?;
    let original = snapshot.clone();
    let mut planner = PatchPlanner::new();
    let _planned = planner.set_menu(fm, profile, FieldValue::Bool(true))?;
    let _planned = planner.set_menu(dv, profile, FieldValue::Bool(false))?;
    let patches = planner.finish()?;
    let changes = exchanges(&snapshot, &patches)?;
    assert_eq!(
        changes.len(),
        1,
        "shared-byte edits must merge into one whole-page exchange"
    );
    let change = changes.first().ok_or("merged change must exist")?;
    let offset = fm.descriptor.address(profile)?.as_usize() - target.address().as_usize();
    for (index, (&before, &after)) in change
        .expected()
        .iter()
        .zip(change.replacement())
        .enumerate()
    {
        assert_eq!(
            before, 0xA5,
            "complete expected bytes must retain the captured before-image"
        );
        assert_eq!(
            after,
            if index == offset { 0xA3 } else { 0xA5 },
            "only the two owned bits may change at byte {index}"
        );
    }
    let preview = patched(&snapshot, &patches)?;
    assert_eq!(
        snapshot, original,
        "planning and preview must never mutate their source snapshot"
    );
    assert_eq!(
        preview.bytes(other.region())?,
        original.bytes(other.region())?,
        "preview must retain unrelated captured pages byte-for-byte"
    );
    assert_eq!(
        value(&preview, selected)?,
        DecodedFieldValue::Bool(true),
        "preview must decode the planned FM bit"
    );
    assert_eq!(
        value(&preview, ScopedMenuField::new(dv, profile)?)?,
        DecodedFieldValue::Bool(false),
        "preview must decode the independent DV bit"
    );
    Ok(())
}

#[test]
fn unknown_stored_enum_is_readable_but_not_a_new_menu_choice() -> TestResult {
    let field = field("radio.RepeaterMode")?;
    let selection = ScopedMenuField::new(field, None)?;
    let pages = selection.pages();
    let target = *pages.first().ok_or("repeater mode must occupy a page")?;
    let snapshot = memory(vec![(target, vec![255; target.len()])])?;
    assert_eq!(
        value(&snapshot, selection)?,
        DecodedFieldValue::Unsigned(255),
        "unknown stored choices must survive diagnostic reads without a substituted default"
    );
    assert!(
        matches!(
            field.parse_value("255"),
            Err(MenuValueError::Schema(SchemaError::Choice {
                source: ChoiceError::DisallowedValue { value: 255 },
                ..
            }))
        ),
        "readable unknown values must not bypass writable menu-domain admission"
    );
    Ok(())
}

#[tokio::test]
async fn reading_cross_page_fields_deduplicates_and_orders_two_profiles() -> TestResult {
    let field = cross_page_field(328_190, Some(PROFILE_STRIDE));
    let off = ScopedMenuField::new(&field, Some(Profile::PmOff))?;
    let pm1 = ScopedMenuField::new(&field, Some(Profile::Pm1))?;
    let expected = [
        page(327_936, 256)?,
        page(328_192, 256)?,
        page(336_128, 256)?,
        page(336_384, 256)?,
    ];
    let mut mock = entry_mock();
    for (index, page) in expected.iter().enumerate() {
        queue_read(
            &mut mock,
            *page,
            &vec![u8::try_from(index + 1)?; page.len()],
        );
    }
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut progress = Vec::new();
    let regions = [pm1, off, pm1, off].map(ScopedMenuField::region);
    let snapshot = session
        .read_regions(&regions, |event| {
            progress.push(event);
            async {}
        })
        .await?;
    assert_eq!(
        snapshot.identity(),
        &fixture::identity()?,
        "the pages belong to the radio that said what it is"
    );
    assert!(
        snapshot.pages().map(|(page, _)| page).eq(expected),
        "repeated selections must read each complete page once in address order"
    );
    assert_eq!(
        value(&snapshot, off)?,
        DecodedFieldValue::Unsigned(0x0202_0101),
        "PM Off must decode only its own captured pages"
    );
    assert_eq!(
        value(&snapshot, pm1)?,
        DecodedFieldValue::Unsigned(0x0404_0303),
        "PM1 must decode only its own captured pages"
    );
    assert_eq!(
        progress,
        (1..=4)
            .map(|done| Progress { done, total: 4 })
            .collect::<Vec<_>>(),
        "progress must count deduplicated transfer units rather than fields"
    );
    assert!(
        session.journal().possibly_written.is_empty(),
        "menu reads cannot create write debt"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_page_that_the_radio_refuses_fails_before_page_traffic() -> TestResult {
    let fm = field("radio.TxEqualizerFmNfm")?;
    let selection = ScopedMenuField::new(fm, Some(Profile::PmOff))?;
    let refused = cross_page_field(420, None);
    let regions = [selection, ScopedMenuField::new(&refused, None)?].map(ScopedMenuField::region);
    let mut mock = entry_mock();
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let callbacks = Cell::new(0);
    let result = session
        .read_regions(&regions, |_| {
            callbacks.set(callbacks.get() + 1);
            async {}
        })
        .await;
    assert!(
        matches!(
            result,
            Err(Error::Mcp(McpError::PageNotReadable { address: 420, .. }))
        ),
        "all fields must be checked before reading even the first of them"
    );
    assert_eq!(
        callbacks.get(),
        0,
        "invalid requests must emit neither intent nor progress"
    );
    assert_eq!(
        session.read_regions(&[], |_| async {}).await?.pages().len(),
        0,
        "empty valid reads must remain traffic-free"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The pages of one bit in two profiles, all bytes zero, and what sets it in
/// the first and to `second_value` in the other.
fn two_profile_patch(second_value: bool) -> Result<(Configuration, PatchSet), TestError> {
    let field = field("radio.TxEqualizerFmNfm")?;
    let mut pages = Vec::new();
    let mut planner = PatchPlanner::new();
    for (profile, value) in [(Profile::PmOff, true), (Profile::Pm1, second_value)] {
        let selected = ScopedMenuField::new(field, Some(profile))?.pages();
        let page = *selected.first().ok_or("equalizer must occupy a page")?;
        pages.push((page, vec![0; page.len()]));
        let _planned = planner.set_menu(field, Some(profile), FieldValue::Bool(value))?;
    }
    Ok((memory(pages)?, planner.finish()?))
}

#[tokio::test]
async fn menu_batch_compares_every_page_before_writing_and_skips_noops() -> TestResult {
    let (snapshot, patches) = two_profile_patch(false)?;
    let exchanges = exchanges(&snapshot, &patches)?;
    let [changed, unchanged] = exchanges.as_slice() else {
        return Err("two profiles must produce two page plans".into());
    };
    assert!(
        !changed.is_noop() && unchanged.is_noop(),
        "fixture must contain one change and one compared no-op"
    );
    let mut mock = entry_mock();
    for change in &exchanges {
        queue_read(&mut mock, change.page(), change.expected());
    }
    queue_verified_write(&mut mock, changed);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut intents = Vec::new();
    let mut progress = Vec::new();
    let report = session
        .compare_exchange_pages(
            &exchanges,
            |change| {
                intents.push(change.clone());
                async { Ok(()) }
            },
            |event| {
                progress.push(event);
                async {}
            },
        )
        .await?;
    assert_eq!(
        report.compared_pages,
        vec![changed.page(), unchanged.page()],
        "all expected pages, including no-ops, must pass fresh comparison"
    );
    assert_eq!(
        report.verified_pages,
        vec![changed.page()],
        "only the changed page may be written and read back"
    );
    assert_eq!(
        report.unchanged_pages,
        vec![unchanged.page()],
        "freshly compared no-ops must be reported separately"
    );
    assert_eq!(
        intents,
        vec![changed.clone()],
        "the journal callback must receive the exact complete change once"
    );
    assert_eq!(
        progress,
        vec![
            Progress { done: 1, total: 2 },
            Progress { done: 2, total: 2 }
        ],
        "completion progress must include the compared no-op"
    );
    assert_eq!(
        session.journal().possibly_written,
        vec![changed.page()],
        "no-op pages must not enter the conservative write journal"
    );
    assert_eq!(
        session.journal().verified,
        vec![changed.page()],
        "only complete immediate readback may mark the changed page verified"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn stale_later_page_prevents_every_write_in_the_menu_batch() -> TestResult {
    let (snapshot, patches) = two_profile_patch(true)?;
    let changes = exchanges(&snapshot, &patches)?;
    let [first, second] = changes.as_slice() else {
        return Err("two profiles must produce two page plans".into());
    };
    let mut stale = second.expected().to_vec();
    *stale
        .last_mut()
        .ok_or("whole page must have a final byte")? = 1;
    let mut mock = entry_mock();
    queue_read(&mut mock, first.page(), first.expected());
    queue_read(&mut mock, second.page(), &stale);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut called = false;
    let result = session
        .compare_exchange_pages(
            &changes,
            |_| {
                called = true;
                async { Ok(()) }
            },
            |_| async {},
        )
        .await;
    let Err(Error::Mcp(McpError::Interrupted {
        possibly_written,
        verified,
        source,
        ..
    })) = result
    else {
        return Err("stale page must return a typed interrupted comparison".into());
    };
    assert!(
        matches!(*source, Error::Mcp(McpError::CompareMismatch { address, offset }) if address == second.page().address().as_u32() && offset == second.page().len() - 1),
        "comparison must cover unrelated bytes through the end of every page"
    );
    assert_eq!(
        (possibly_written, verified),
        (0, 0),
        "a later stale page must stop the batch before an earlier page is written"
    );
    assert!(
        !called,
        "stale whole-page comparison must precede every journaled write intent"
    );
    assert!(
        session.journal().possibly_written.is_empty(),
        "failed preflight cannot create write debt"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn uncertain_read_refuses_even_an_empty_menu_request_without_more_traffic() -> TestResult {
    let selection = ScopedMenuField::new(field("radio.RepeaterMode")?, None)?;
    let pages = selection.pages();
    let target = *pages.first().ok_or("repeater mode must occupy a page")?;
    let mut mock = entry_mock();
    mock.expect_hang(&Header::read_request(target));
    // It gets lone ACKs for a while, and the exit then.
    mock.expect_hang(b"E");
    mock.expect_any_write();
    mock.pend_when_empty();
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let silent = session
        .read_regions(&[selection.region()], |_| async {})
        .await;
    assert!(
        matches!(silent, Err(Error::Timeout { .. })),
        "a radio that answers nothing more must fail the exchange: {silent:?}"
    );
    assert!(
        matches!(
            session.read_regions(&[], |_| async {}).await,
            Err(Error::Mcp(McpError::RecoveryRequired))
        ),
        "empty selection must not conceal recovery-required session state"
    );
    drop(session);
    radio.into_transport().assert_complete();
    Ok(())
}
