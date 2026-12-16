use super::*;
use crate::RegularChannel;
use crate::protocol::programming::{self, PAGE_SIZE, TOTAL_SIZE};
use crate::radio::programming::{McpPageExchangeError, McpPageExchangeOperationError};
use crate::types::{MemoryChannelBand, StoredChannel};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn blank_image() -> Result<MemoryImage, MemoryError> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = image.channels_mut();
    for number in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(number))?;
    }
    Ok(image)
}

fn entry(
    number: u16,
    name: &str,
    frequency: u32,
    mode: ChannelMode,
    group: u8,
) -> Result<ChannelEntry, Box<dyn std::error::Error>> {
    let mut record = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
    record.receive_frequency = Frequency::new(frequency);
    record.mode = mode;
    Ok(ChannelEntry::new_programmed(
        RegularChannel::new(number)?,
        ChannelDisplayName::new(name)?,
        record,
        MemoryChannelBand::Vhf,
        MemoryGroup::new(group)?,
        false,
    )?)
}

#[test]
fn page_changes_include_hidden_vfo_bytes_and_read_only_pages() -> TestResult {
    let original = blank_image()?;
    let mut current = original.clone();
    assert_eq!(original.page_changes(&current).count(), 0);
    current.write_region(0x639, &[0x40])?;
    assert!(
        original.menu_changes(&current)?.is_empty(),
        "saved VFO outside the menu"
    );
    assert!(
        original.channel_changes(&current)?.is_empty(),
        "regular channels unchanged"
    );
    assert_eq!(original.backup_delta(&current)?.pages, 1);
    current.write_region(0x6ff, &[0x12, 0x34])?;
    *current
        .as_raw_mut()
        .last_mut()
        .ok_or("missing factory page")? = 1;
    let changes: Vec<_> = original
        .page_changes(&current)
        .map(|change| {
            (
                change.page().as_raw(),
                change.first_offset(),
                change.changed_bytes(),
            )
        })
        .collect();
    assert_eq!(
        changes,
        [
            (6, 0x639, 2),
            (7, 0x700, 1),
            (McpPage::MAX, TOTAL_SIZE - 1, 1)
        ]
    );
    assert!(
        current
            .page_changes(&original)
            .eq(original.page_changes(&current)),
        "symmetric page summary"
    );
    Ok(())
}

#[test]
fn backup_extension_requires_a_complete_configuration() -> TestResult {
    use crate::sdcard::config::{ConfigFileModel, ConfigHeader};

    let raw = blank_image()?;
    let header = ConfigHeader::new(ConfigFileModel::ThD75A, [0; 4]);
    let mut sd = RadioConfig::new(header, raw.clone())?.to_bytes();
    let binary = Path::new("memory.bin");
    let config = Path::new("saved.D75");
    let from_raw = MemoryImage::from_backup_bytes(binary, raw.clone().into_raw())?;
    assert_eq!(from_raw.as_raw(), raw.as_raw());
    for path in [binary, config] {
        let decoded = MemoryImage::from_backup_bytes(path, sd.clone())?;
        assert_eq!(decoded.as_raw(), raw.as_raw());
    }
    sd.truncate(TOTAL_SIZE);
    assert!(
        MemoryImage::from_backup_bytes(config, sd).is_err(),
        "truncated SD file"
    );
    Ok(())
}

#[test]
fn backup_changes_retain_full_records_and_skip_unused_bytes() -> TestResult {
    let mut first = blank_image()?;
    let original = entry(0, "Park", 145_000_000, ChannelMode::Fm, 0)?;
    let removed = entry(7, "Hill", 146_000_000, ChannelMode::Fm, 2)?;
    first.channels_mut().set(&original)?;
    first.channels_mut().set(&removed)?;

    let mut second = first.clone();
    let replacement = entry(0, "East", 145_500_000, ChannelMode::Am, 1)?;
    let added = entry(999, "Field", 147_000_000, ChannelMode::Fm, 0)?;
    second.channels_mut().set(&replacement)?;
    second
        .channels_mut()
        .set(&ChannelEntry::empty(removed.number()))?;
    second.channels_mut().set(&added)?;
    second.write_region(0x4000 + StoredChannel::BYTE_SIZE, &[0x12])?;
    let group = MemoryGroup::new(1)?;
    let label = ChannelDisplayName::new("Local ")?;
    second.channels_mut().set_group_name(group, &label)?;

    let changes = first.channel_changes(&second)?;
    let [edit, removal, addition] = changes.as_slice() else {
        return Err("expected exactly three changed slots".into());
    };
    assert_eq!(edit.before(), &original);
    assert_eq!(edit.after(), &replacement);
    assert_eq!(removal.before(), &removed);
    assert!(!removal.after().is_programmed(), "slot was cleared");
    assert!(!addition.before().is_programmed(), "slot was empty");
    assert_eq!(addition.after(), &added);
    assert_eq!(
        first.group_name_changes(&second)?,
        vec![GroupNameChange {
            group,
            before: ChannelDisplayName::default(),
            after: label,
        }]
    );
    assert_eq!(first.menu_changes(&second)?, []);
    Ok(())
}

#[test]
fn backup_search_filters_before_duplicates_and_preserves_order_for_ties() -> TestResult {
    let mut image = blank_image()?;
    let a = entry(9, "Z Park", 145_000_000, ChannelMode::Fm, 1)?;
    let b = entry(20, "A PARK", 145_000_000, ChannelMode::Fm, 1)?;
    let am = entry(21, "Park", 145_000_000, ChannelMode::Am, 1)?;
    let other_group = entry(22, "Park", 146_000_000, ChannelMode::Fm, 2)?;
    let single = entry(23, "Park", 146_000_000, ChannelMode::Fm, 1)?;
    let no_match = entry(99, "Lake", 145_000_000, ChannelMode::Fm, 1)?;
    for channel in [&a, &b, &am, &other_group, &single, &no_match] {
        image.channels_mut().set(channel)?;
    }
    let mut query = ChannelQuery {
        group: Some(MemoryGroup::new(1)?),
        name_contains: Some(ChannelDisplayName::new("park")?),
        duplicates_only: true,
        order: ChannelOrder::Name,
        ..ChannelQuery::default()
    };
    let channels = image.channels();
    assert_eq!(channels.search(&query)?, [&b, &a].map(Clone::clone));
    query.order = ChannelOrder::Frequency;
    assert_eq!(channels.search(&query)?, [a, b]);
    query.duplicates_only = false;
    query.mode = Some(ChannelMode::Am);
    query.frequency = Some(Frequency::new(145_000_000));
    assert_eq!(channels.search(&query)?, [am]);
    query.frequency = Some(Frequency::new(146_000_000));
    assert_eq!(channels.search(&query)?, []);
    Ok(())
}

#[test]
fn backup_diff_and_plan_preserve_unselected_bits_and_off_menu_values() -> TestResult {
    let mut current = blank_image()?;
    current.write_region(0x1084, &[0x82])?;
    let mut backup = current.clone();
    backup.write_region(0x1084, &[0x83])?;
    let key = menu_field("radio.KeyLockTypeKeyLock").ok_or("key lock field")?;
    let both = current.menu_changes(&backup)?;
    let [changed] = both.as_slice() else {
        return Err("expected one changed bit".into());
    };
    assert_eq!(changed.field(), key);
    assert_eq!(changed.before(), &DecodedFieldValue::Bool(false));
    assert_eq!(changed.after(), &DecodedFieldValue::Bool(true));

    backup.write_region(0x1084, &[1])?;
    backup.write_region(0x107a, &[31])?;
    let pf1 = menu_field("radio.Pf1PfKey").ok_or("PF1 field")?;
    let diffs = current.menu_changes(&backup)?;
    assert!(
        diffs
            .iter()
            .any(|change| change.field() == pf1
                && change.after() == &DecodedFieldValue::Unsigned(31)),
        "off-menu value missing from diff"
    );
    let mut page = [0; PAGE_SIZE];
    page[0x84] = 0x82;
    let snapshot = MenuFieldSnapshot::from_pages(vec![(key.descriptor.page()?, page)])?;
    let plan = MenuRestore::plan(&snapshot, &backup, &[key, key])?;
    assert_eq!(plan.changes(), both);
    current.apply_menu_patches(plan.patches())?;
    assert_eq!(current.read_region(0x1084, 1), Some([0x83].as_slice()));
    assert_eq!(current.read_region(0x107a, 1), Some([0].as_slice()));

    let result = MenuRestore::plan(&snapshot, &backup, &[key, pf1]);
    assert!(
        matches!(
            result,
            Err(MenuRestoreError::Schema(SchemaError::DisallowedValue {
                value: 31,
                ..
            }))
        ),
        "{result:?}"
    );
    let mut custom = *key;
    custom.descriptor.name = "other";
    let result = MenuRestore::plan(&snapshot, &backup, &[&custom]);
    assert!(
        matches!(result, Err(MenuRestoreError::UnrecognizedField { .. })),
        "{result:?}"
    );
    let empty = MenuFieldSnapshot::from_pages(Vec::new())?;
    let result = MenuRestore::plan(&empty, &backup, &[key]);
    assert!(
        matches!(
            result,
            Err(MenuRestoreError::Schema(
                SchemaError::SnapshotPageMissing { .. }
            ))
        ),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn selective_restore_round_trip_verifies_each_page_and_retains_identity() -> TestResult {
    let field = menu_field("radio.Beep").ok_or("beep field")?;
    let page = WritableMcpPage::new(0x10)?;
    let mut original = [0; PAGE_SIZE];
    original[0x72] = 3;
    let mut changed = original;
    changed[0x71] = 1;
    let read = programming::build_read_command(page.page());
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    for (before, after) in [(&original, &changed), (&changed, &original)] {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        mock.expect(&read, programming::build_write_command(page, before));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let write = programming::build_write_command(page, after);
        mock.expect(&write, &[programming::ACK]);
        mock.expect(&read, &write);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    }
    let mut radio = Radio::new(mock);
    let _identity = radio.get_serial_information().await?;
    let mut image = blank_image()?;
    image.write_region(0x1000, &original)?;
    let mut backup = image.clone();
    backup.write_region(0x1071, &[1, 6])?;
    let initial = image.clone();
    for source in [&backup, &initial] {
        let snapshot = image.menu_snapshot(&[field])?;
        let plan = MenuRestore::plan(&snapshot, source, &[field])?;
        image.apply_menu_patches(plan.patches())?;
        assert_eq!(plan.apply(&mut radio).await?, [page]);
    }
    assert_eq!(image.as_raw(), initial.as_raw());
    radio.transport.assert_complete();
    radio.transport.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_apply_rejects_stale_neighbor_before_any_write() -> TestResult {
    let field = menu_field("radio.Beep").ok_or("beep field")?;
    let page = WritableMcpPage::new(0x10)?;
    let snapshot = MenuFieldSnapshot::from_pages(vec![(page.page(), [0; PAGE_SIZE])])?;
    let mut backup = blank_image()?;
    let mut radio = Radio::new(MockTransport::new());
    let no_changes = MenuRestore::plan(&snapshot, &backup, &[field])?;
    assert_eq!(no_changes.apply(&mut radio).await?, []);
    radio.transport.assert_complete();
    assert!(
        radio.transport.writes().is_empty(),
        "unchanged settings made a request"
    );

    backup.write_region(0x1071, &[1])?;
    let plan = MenuRestore::plan(&snapshot, &backup, &[field])?;
    let mut live = [0; PAGE_SIZE];
    live[0x72] = 3;
    let mock = &mut radio.transport;
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    mock.expect(
        &programming::build_read_command(page.page()),
        programming::build_write_command(page, &live),
    );
    mock.expect(&[programming::ACK], &[programming::ACK]);
    mock.expect(&[programming::EXIT], &[programming::ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    let result = plan.apply(&mut radio).await;
    assert!(
        matches!(&result, Err(Error::McpPageExchange(McpPageExchangeError::Operation { operation, possibly_written_pages }))
        if matches!(**operation, McpPageExchangeOperationError::CompareMismatch {offset: 0x72, ..}) && possibly_written_pages.is_empty()),
        "{result:?}"
    );
    radio.transport.assert_complete();
    radio.transport.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_apply_reports_acknowledged_but_unverified_page() -> TestResult {
    let field = menu_field("radio.Beep").ok_or("beep field")?;
    let page = WritableMcpPage::new(0x10)?;
    let mut current = [0; PAGE_SIZE];
    current[0x72] = 3;
    let snapshot = MenuFieldSnapshot::from_pages(vec![(page.page(), current)])?;
    let mut backup = blank_image()?;
    backup.write_region(0x1071, &[1, 6])?;
    let plan = MenuRestore::plan(&snapshot, &backup, &[field])?;
    let mut desired = current;
    desired[0x71] = 1;
    let read = programming::build_read_command(page.page());
    let response = programming::build_write_command(page, &current);
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    mock.expect(&read, &response);
    mock.expect(&[programming::ACK], &[programming::ACK]);
    mock.expect(
        programming::build_write_command(page, &desired),
        &[programming::ACK],
    );
    mock.expect(&read, &response);
    mock.expect(&[programming::ACK], &[programming::ACK]);
    mock.expect(&[programming::EXIT], &[programming::ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    let mut radio = Radio::new(mock);
    let result = plan.apply(&mut radio).await;
    let Err(Error::McpPageExchange(McpPageExchangeError::Operation {
        operation,
        possibly_written_pages,
    })) = result
    else {
        return Err(format!("expected readback failure, got {result:?}").into());
    };
    assert_eq!(possibly_written_pages, [page]);
    assert!(
        matches!(&*operation, McpPageExchangeOperationError::Write { source, .. }
        if matches!(**source, Error::McpVerifyMismatch { offset: 0x71, expected: 1, actual: 0, .. })),
        "{operation:?}"
    );
    radio.transport.assert_complete();
    radio.transport.assert_reopen_script_complete();
    Ok(())
}
