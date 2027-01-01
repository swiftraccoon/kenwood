//! Planning channels, writing them to a scripted radio and taking them back.

use super::*;
use crate::Radio;
use crate::protocol::programming::{self, ACK, TOTAL_SIZE};
use crate::radio::programming::{
    McpPageExchangeError, McpPageExchangeOperationError, PageSequence,
};
use crate::types::{ChannelDisplayName, Frequency, MemoryChannelBand, MemoryGroup, StoredChannel};
use kenwood_transport::{MockTransport, Transport, TransportError};

mod fields;
mod management;
mod operation;
mod reverse;

type BoxError = Box<dyn std::error::Error>;
type TestResult = Result<(), BoxError>;
const AE: &[u8] = b"AE SYN00001,K01\r";

fn blank() -> Result<MemoryImage, MemoryError> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = image.channels_mut();
    for number in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(number))?;
    }
    image.write_region(0x40F0, &[0xA5; 16])?;
    Ok(image)
}

fn entry(number: u16, name: &str) -> Result<ChannelEntry, BoxError> {
    let mut record = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
    record.receive_frequency = Frequency::new(145_240_000);
    Ok(ChannelEntry::new_programmed(
        RegularChannel::new(number)?,
        ChannelDisplayName::new(name)?,
        record,
        MemoryChannelBand::Vhf,
        MemoryGroup::new(2)?,
        false,
    )?)
}

#[test]
fn creation_rename_and_deletion_guard_the_last_regular_slot() -> TestResult {
    let original = blank()?;
    let mut image = original.clone();
    let slot = entry(999, "LAST")?;
    let number = slot.number();
    let create = ChannelPlan::create(&image, &slot)?;
    assert_eq!(
        create
            .writes()
            .map(WritableMcpPage::as_raw)
            .collect::<Vec<_>>(),
        [0xE6, 0x13E, 0x2F]
    );
    create.apply_to_image(&mut image)?;
    assert_eq!(image.channels().get(number)?, slot);
    let renamed = slot.with_name(ChannelDisplayName::new("LAST NAME")?);
    let edit = ChannelPlan::edit(&image, &renamed)?;
    assert_eq!(
        edit.writes().collect::<Vec<_>>(),
        [WritableMcpPage::new(0x13E)?]
    );
    edit.apply_to_image(&mut image)?;
    assert_eq!(image.channels().get(number)?, renamed);
    let delete = ChannelPlan::delete(&image, number)?;
    assert_eq!(delete.writes().next(), Some(WritableMcpPage::new(0x2F)?));
    delete.apply_to_image(&mut image)?;
    assert_eq!(image.as_raw(), original.as_raw());
    Ok(())
}

#[test]
fn intents_reject_occupied_missing_empty_and_malformed_replacements() -> TestResult {
    let mut image = blank()?;
    let slot = entry(0, "ZERO")?;
    let number = slot.number();
    let empty = ChannelEntry::empty(number);
    assert_eq!(
        ChannelPlan::edit(&image, &slot),
        Err(ChannelPlanError::Empty(number))
    );
    assert_eq!(
        ChannelPlan::delete(&image, number),
        Err(ChannelPlanError::Empty(number))
    );
    assert_eq!(
        ChannelPlan::create(&image, &empty),
        Err(ChannelPlanError::EmptyReplacement(number))
    );
    image.channels_mut().set(&slot)?;
    assert_eq!(
        ChannelPlan::create(&image, &slot),
        Err(ChannelPlanError::Occupied(number))
    );
    assert_eq!(
        ChannelPlan::edit(&image, &empty),
        Err(ChannelPlanError::EmptyReplacement(number))
    );
    let mut broken = image.clone();
    broken.write_region(0x4000, &[0; 4])?;
    let invalid = ChannelPlan::restore(&image, &broken, &[number]);
    assert!(
        matches!(invalid, Err(ChannelPlanError::Memory(_))),
        "{invalid:?}"
    );
    Ok(())
}

#[test]
fn edit_retains_unknown_flag_and_record_bits_but_restore_uses_exact_backup() -> TestResult {
    let mut image = blank()?;
    let slot = entry(0, "FIRST")?;
    image.channels_mut().set(&slot)?;
    image.write_region(0x2000, &[0x08, 0x80, 0x07, 0x52])?;
    image.write_region(0x400C, &[0xC0, 0x80, 0xCC])?;
    image.write_region(0x4027, &[0x80])?;
    let original = image.clone();
    let replacement = entry(0, "SECOND")?;
    let edit = ChannelPlan::edit(&image, &replacement)?;
    edit.apply_to_image(&mut image)?;
    assert_eq!(
        image.read_region(0x2000, 4),
        Some([0x08, 0x80, 0x02, 0x52].as_slice())
    );
    assert_eq!(
        image.read_region(0x4000, 40),
        original.read_region(0x4000, 40)
    );
    assert_eq!(image.channels().name(slot.number())?, *replacement.name());
    let mut backup = original;
    backup.channels_mut().set(&replacement)?;
    ChannelPlan::restore(&image, &backup, &[slot.number()])?.apply_to_image(&mut image)?;
    assert_eq!(image.as_raw(), backup.as_raw());
    Ok(())
}

#[test]
fn stale_page_keeps_the_entire_preview_intact() -> TestResult {
    let mut image = blank()?;
    let plan = ChannelPlan::create(&image, &entry(0, "CHANGED")?)?;
    image.channels_mut().set(&entry(63, "NEIGHBOR")?)?;
    let snapshot = image.clone();
    assert_eq!(
        plan.apply_to_image(&mut image),
        Err(ChannelPlanError::StalePage(WritableMcpPage::new(0x20)?))
    );
    assert_eq!(image.as_raw(), snapshot.as_raw());
    Ok(())
}

#[test]
fn mixed_restore_compares_an_unchanged_selected_slot_before_adding_another() -> TestResult {
    let mut image = blank()?;
    let extra = entry(999, "LAST")?;
    let mut backup = image.clone();
    backup.channels_mut().set(&extra)?;
    let plan = ChannelPlan::restore(&image, &backup, &[RegularChannel::new(0)?, extra.number()])?;
    assert_eq!(plan.changes().len(), 1);
    assert_eq!(plan.writes().count(), 3);
    image.channels_mut().set(&entry(0, "CHANGED")?)?;
    let current = image.clone();
    let result = plan.apply_to_image(&mut image);
    assert!(
        matches!(result, Err(ChannelPlanError::StalePage(_))),
        "{result:?}"
    );
    assert_eq!(image.as_raw(), current.as_raw());
    Ok(())
}

fn identify(mock: &mut MockTransport, serial: &[u8]) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", serial);
}

fn read(mock: &mut MockTransport, image: &MemoryImage, page: WritableMcpPage) {
    mock.expect(
        &programming::build_read_command(page.page()),
        programming::build_write_command(page, page_bytes(image, page)),
    );
    mock.expect(&[ACK], &[ACK]);
}

fn begin(mock: &mut MockTransport, image: &MemoryImage, pages: &[WritableMcpPage]) {
    identify(mock, AE);
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    for &page in pages {
        read(mock, image, page);
    }
}

fn write(mock: &mut MockTransport, page: WritableMcpPage, new: &MemoryImage, actual: &MemoryImage) {
    mock.expect(
        programming::build_write_command(page, page_bytes(new, page)),
        &[ACK],
    );
    read(mock, actual, page);
}

fn exit(mock: &mut MockTransport) {
    mock.expect(&[programming::EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
}

fn complete(radio: &Radio<MockTransport>) {
    radio.transport.assert_complete();
    radio.transport.assert_reopen_script_complete();
}

#[tokio::test(start_paused = true)]
async fn selective_batch_retires_before_replacing_and_rolls_back_in_reverse() -> TestResult {
    let mut initial = blank()?;
    let old = entry(0, "OLD")?;
    let new = entry(1, "NEW")?;
    initial.channels_mut().set(&old)?;
    initial.channels_mut().set(&entry(3, "LOCAL")?)?;
    let mut backup = blank()?;
    backup.channels_mut().set(&new)?;
    backup.channels_mut().set(&entry(3, "UNSELECTED")?)?;
    backup.write_region(0x40F0, &[0; 16])?;
    let plan = ChannelPlan::restore(
        &initial,
        &backup,
        &[new.number(), old.number(), new.number()],
    )?;
    assert_eq!(plan.changes().len(), 2);
    let mut retired = initial.clone();
    retired
        .channels_mut()
        .set(&ChannelEntry::empty(old.number()))?;
    let mut expected = retired.clone();
    expected.channels_mut().set(&new)?;
    let mut preview = initial.clone();
    plan.apply_to_image(&mut preview)?;
    assert_eq!(preview.as_raw(), expected.as_raw());
    let flags = WritableMcpPage::new(0x20)?;
    let data = WritableMcpPage::new(0x40)?;
    let names = WritableMcpPage::new(0x100)?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[flags, data, names]);
    write(&mut mock, flags, &retired, &retired);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &expected);
    write(&mut mock, flags, &expected, &expected);
    exit(&mut mock);
    begin(&mut mock, &expected, &[flags, names, data]);
    write(&mut mock, flags, &retired, &retired);
    write(&mut mock, names, &initial, &initial);
    write(&mut mock, data, &initial, &initial);
    write(&mut mock, flags, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let receipt = plan.apply(&mut radio).await?;
    assert_eq!(receipt.written_pages(), [flags, data, names, flags]);
    assert_eq!(
        receipt.rollback(&mut radio).await?,
        [flags, names, data, flags]
    );
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn rename_compares_untouched_data_and_flags_before_writing() -> TestResult {
    let mut initial = blank()?;
    let slot = entry(0, "OLD")?;
    initial.channels_mut().set(&slot)?;
    let plan = ChannelPlan::edit(&initial, &entry(0, "NEW")?)?;
    let mut actual = initial;
    actual.channels_mut().set(&entry(63, "NEIGHBOR")?)?;
    let [flags, data, names] = channel_pages(slot.number());
    let mut mock = MockTransport::new();
    begin(&mut mock, &actual, &[data, names, flags]);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let Err(ChannelProgramError::Exchange(failure)) = plan.apply(&mut radio).await else {
        return Err("stale flag page did not stop the rename".into());
    };
    assert!(
        matches!(failure.exchange(), McpPageExchangeError::Operation{operation, ..}
        if matches!(operation.as_ref(), McpPageExchangeOperationError::CompareMismatch {page,..} if *page == flags)),
        "expected a stale flag comparison"
    );
    assert!(
        failure.exchange().possibly_written_pages().is_empty(),
        "unexpected writes"
    );
    assert_eq!(failure.recovery(&actual)?, None);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn partial_write_requires_one_exact_observed_state_for_explicit_recovery() -> TestResult {
    let initial = blank()?;
    let slot = entry(0, "LOCAL")?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let mut expected = initial.clone();
    expected.channels_mut().set(&slot)?;
    let mut partial = initial.clone();
    partial.write_region(0x4000, &slot.data().to_bytes())?;
    let [flags, data, names] = channel_pages(slot.number());
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[data, names, flags]);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &initial);
    exit(&mut mock);
    begin(&mut mock, &partial, &[data, flags, names]);
    write(&mut mock, data, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let Err(ChannelProgramError::Exchange(failure)) = plan.apply(&mut radio).await else {
        return Err("name mismatch did not stop creation".into());
    };
    assert_eq!(failure.exchange().possibly_written_pages(), &[data, names]);
    let mut torn = partial.clone();
    torn.write_region(0x10000, b"L")?;
    assert_eq!(
        failure.recovery(&torn),
        Err(ChannelPlanError::StalePage(names))
    );
    assert!(
        failure.recovery(&initial).is_err(),
        "a verified page disappeared"
    );
    assert!(
        failure.recovery(&expected).is_err(),
        "flag published without a write"
    );
    let mut landed = partial.clone();
    landed.write_region(0x10000, &slot.name().to_wire_bytes())?;
    let both = failure.recovery(&landed)?.ok_or("missing full recovery")?;
    assert_eq!(both.written_pages(), &[data, names]);
    let receipt = failure
        .recovery(&partial)?
        .ok_or("missing partial recovery")?;
    assert_eq!(receipt.written_pages(), &[data]);
    assert_eq!(receipt.rollback(&mut radio).await?, [data]);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn rollback_rejects_another_identity_and_can_resume_after_readback_failure() -> TestResult {
    let initial = blank()?;
    let slot = entry(0, "LOCAL")?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let mut expected = initial.clone();
    expected.channels_mut().set(&slot)?;
    let [flags, data, names] = channel_pages(slot.number());
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[data, names, flags]);
    for page in [data, names, flags] {
        write(&mut mock, page, &expected, &expected);
    }
    exit(&mut mock);
    begin(&mut mock, &expected, &[flags, names, data]);
    write(&mut mock, flags, &initial, &initial);
    write(&mut mock, names, &initial, &expected);
    exit(&mut mock);
    let mut partial = expected.clone();
    partial.write_region(
        0x2000,
        &ChannelEntry::empty(slot.number()).flag().to_wire_bytes(),
    )?;
    begin(&mut mock, &partial, &[names, data, flags]);
    write(&mut mock, names, &initial, &initial);
    write(&mut mock, data, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let receipt = plan.apply(&mut radio).await?;
    let mut other = MockTransport::new();
    identify(&mut other, b"AE SYN00002,K01\r");
    let mut wrong = Radio::new(other);
    let refused = receipt.rollback(&mut wrong).await;
    assert!(
        matches!(refused, Err(ChannelProgramError::DifferentRadio)),
        "{refused:?}"
    );
    complete(&wrong);
    let Err(ChannelProgramError::Exchange(failure)) = receipt.rollback(&mut radio).await else {
        return Err("interrupted rollback reported success".into());
    };
    let remainder = failure.recovery(&partial)?.ok_or("no continuation")?;
    assert_eq!(remainder.rollback(&mut radio).await?, [names, data]);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn sparse_refresh_updates_shared_pages_and_empty_plans_skip_radio_io() -> TestResult {
    let mut initial = blank()?;
    let mut actual = initial.clone();
    let slot = entry(0, "REMOTE")?;
    actual.channels_mut().set(&slot)?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &actual, &channel_pages(slot.number()));
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    initial
        .refresh_channel_pages(
            &mut radio,
            &[RegularChannel::new(1)?, slot.number(), slot.number()],
        )
        .await?;
    assert_eq!(initial.as_raw(), actual.as_raw());
    initial.refresh_channel_pages(&mut radio, &[]).await?;
    let receipt = ChannelPlan::edit(&actual, &slot)?.apply(&mut radio).await?;
    assert!(
        receipt.written_pages().is_empty(),
        "unchanged edit wrote pages"
    );
    assert!(
        receipt.rollback(&mut radio).await?.is_empty(),
        "empty receipt wrote pages"
    );
    complete(&radio);
    Ok(())
}

#[tokio::test]
async fn repeated_pages_require_a_chain_on_a_channel_flag_page() -> TestResult {
    let mut radio = Radio::new(MockTransport::new());
    for (number, second_expected) in [(0x20, 0), (0x40, 1)] {
        let page = WritableMcpPage::new(number)?;
        let steps = [
            McpPageExchange::new(page, [0; PAGE_SIZE], [1; PAGE_SIZE]),
            McpPageExchange::new(page, [second_expected; PAGE_SIZE], [2; PAGE_SIZE]),
        ];
        let result = radio
            .compare_exchange_page_sequence(&steps, PageSequence::ChannelFlags)
            .await;
        assert!(
            matches!(result, Err(McpPageExchangeError::DuplicatePage { .. })),
            "{result:?}"
        );
    }
    complete(&radio);
    Ok(())
}

#[test]
fn copy_round_trips_flags_and_compares_the_source_pages() -> TestResult {
    let mut image = blank()?;
    let source = RegularChannel::new(0)?;
    let destination = RegularChannel::new(999)?;
    assert_eq!(
        ChannelPlan::copy(&image, source, destination),
        Err(ChannelPlanError::Empty(source))
    );
    image.channels_mut().set(&entry(0, "SOURCE")?)?;
    image.write_region(0x2000, &[0x08, 0x80, 0x07, 0x52])?;
    image.write_region(0x400C, &[0xC0, 0x80, 0xCC])?;
    let original = image.channels().get(source)?;
    assert_eq!(ChannelDraft::from_entry(&original)?.into_entry()?, original);
    let copy = ChannelPlan::copy(&image, source, destination)?;
    assert_eq!(copy.changes().len(), 1);
    assert_eq!(copy.writes().count(), 3);
    let mut stale = image.clone();
    stale.channels_mut().set(&entry(0, "CHANGED")?)?;
    let result = copy.apply_to_image(&mut stale);
    assert!(
        matches!(result, Err(ChannelPlanError::StalePage(_))),
        "{result:?}"
    );
    copy.apply_to_image(&mut image)?;
    let copied = image.channels().get(destination)?;
    assert_eq!(copied.name(), original.name());
    assert_eq!(copied.flag(), original.flag());
    assert_eq!(copied.data(), original.data());
    assert_eq!(
        ChannelPlan::copy(&image, source, destination),
        Err(ChannelPlanError::Occupied(destination))
    );
    Ok(())
}

#[test]
fn channel_draft_validates_fresh_and_edited_receive_markers() -> TestResult {
    let number = RegularChannel::new(703)?;
    let draft = |hz| {
        ChannelDraft::new(
            number,
            ChannelDisplayName::new("TEST")?,
            Frequency::new(hz),
            MemoryChannelBand::Vhf,
        )
    };
    assert!(draft(0).is_err(), "zero is the unused marker");
    let mut edited = draft(145_000_000)?;
    assert_eq!(edited.group, MemoryGroup::new(7)?);
    edited.scan_lockout = true;
    edited.record.mode = crate::types::ChannelMode::Am;
    let entry = edited.into_entry()?;
    let mut reopened = ChannelDraft::from_entry(&entry)?;
    assert!(reopened.scan_lockout, "lockout survived round trip");
    assert_eq!(reopened.record.mode, crate::types::ChannelMode::Am);
    reopened.record.receive_frequency = Frequency::new(u32::MAX);
    assert!(reopened.into_entry().is_err(), "erased marker rejected");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn journal_restarts_after_partial_write_and_guards_untouched_neighbors() -> TestResult {
    use crate::recovery::{RecoveryError, RecoveryJournal, RecoveryOutcome, test_journal};
    let initial = blank()?;
    let slot = entry(0, "LOCAL")?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let mut expected = initial.clone();
    expected.channels_mut().set(&slot)?;
    let mut partial = initial.clone();
    partial.write_region(0x4000, &slot.data().to_bytes())?;
    let mut stale = partial.clone();
    stale.write_region(0x40FF, &[1])?;
    let [flags, data, names] = channel_pages(slot.number());

    let journal = test_journal()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[data, names, flags]);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let failure = plan.apply_journaled(&mut radio, &journal).await;
    assert!(
        matches!(
            failure,
            Err(RecoveryError::Channels(ChannelProgramError::Exchange(_)))
        ),
        "{failure:?}"
    );
    complete(&radio);
    let file = RecoveryJournal::new(journal.path());
    let summary = file.summary()?.ok_or("missing partial write journal")?;
    assert_eq!(summary.pages, [flags, data, names]);

    let mut mock = MockTransport::new();
    identify(&mut mock, b"AE SYN00002,K01\r");
    let mut other = Radio::new(mock);
    let wrong = file.recover(&mut other).await;
    assert!(
        matches!(
            wrong,
            Err(RecoveryError::Channels(ChannelProgramError::DifferentRadio))
        ),
        "{wrong:?}"
    );
    complete(&other);

    let mut mock = MockTransport::new();
    begin(&mut mock, &stale, &[flags, data, names]);
    exit(&mut mock);
    begin(&mut mock, &partial, &[flags, data, names]);
    exit(&mut mock);
    begin(&mut mock, &partial, &[data, flags, names]);
    write(&mut mock, data, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let mismatch = file.recover(&mut radio).await;
    assert!(
        matches!(mismatch, Err(RecoveryError::Stale)),
        "{mismatch:?}"
    );
    assert_eq!(file.recover(&mut radio).await?, RecoveryOutcome::Restored);
    assert_eq!(file.inspect()?, None);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn journal_removes_clean_compare_failure_and_can_accept_verified_changes() -> TestResult {
    use crate::recovery::{RecoveryError, RecoveryKind, test_journal};
    let initial = blank()?;
    let slot = entry(0, "NEW")?;
    let mut expected = initial.clone();
    expected.channels_mut().set(&slot)?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let [flags, data, names] = channel_pages(slot.number());
    let journal = test_journal()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &expected, &[data, names, flags]);
    exit(&mut mock);
    begin(&mut mock, &initial, &[data, names, flags]);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &expected);
    write(&mut mock, flags, &expected, &expected);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let stale = plan.apply_journaled(&mut radio, &journal).await;
    assert!(
        matches!(stale, Err(RecoveryError::Channels(_))),
        "{stale:?}"
    );
    assert_eq!(journal.inspect()?, None);
    let _receipt = plan.apply_journaled(&mut radio, &journal).await?;
    assert_eq!(journal.inspect()?, Some(RecoveryKind::Channels));
    journal.discard()?;
    assert_eq!(journal.inspect()?, None);
    complete(&radio);
    Ok(())
}

/// A radio beside which a file gets another name when programming mode ends.
///
/// The file is open then. If it were deleted, Windows could keep its name until
/// it is closed.
struct MovesFile(MockTransport, std::path::PathBuf);

impl MovesFile {
    /// Where the file at the path is afterwards.
    fn moved(path: &std::path::Path) -> std::path::PathBuf {
        path.with_extension("moved")
    }
}

impl Transport for MovesFile {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data == [programming::EXIT] {
            std::fs::rename(&self.1, Self::moved(&self.1)).map_err(TransportError::Write)?;
        }
        self.0.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buf).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.reopen().await
    }
}

#[tokio::test(start_paused = true)]
async fn if_the_journal_cannot_be_removed_the_error_also_says_why_nothing_was_written() -> TestResult
{
    use crate::recovery::{RecoveryError, test_journal};
    let initial = blank()?;
    let slot = entry(0, "NEW")?;
    let mut changed = initial.clone();
    changed.channels_mut().set(&slot)?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let [flags, data, names] = channel_pages(slot.number());
    let journal = test_journal()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &changed, &[data, names, flags]);
    exit(&mut mock);
    let mut radio = Radio::new(MovesFile(mock, journal.path().to_owned()));
    let result = plan.apply_journaled(&mut radio, &journal).await;
    std::fs::remove_file(MovesFile::moved(journal.path()))?;
    let Err(error @ RecoveryError::ChangeAndCleanup { .. }) = result else {
        return Err(format!("both failed: {result:?}").into());
    };
    let text = error.to_string();
    let page = format!("0x{data:04X}");
    assert!(text.contains(&page), "why nothing was written: {text}");
    assert!(text.contains("nothing was written"), "the radio: {text}");
    assert!(text.contains("cannot be removed"), "the journal: {text}");
    radio.transport.0.assert_complete();
    radio.transport.0.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn journal_requires_every_compare_and_a_successful_sync_before_writing() -> TestResult {
    use crate::recovery::{Action, Record, RecoveryError, test_journal};
    use crate::types::{ModelCode, SerialInformation, SerialNumber};
    let initial = blank()?;
    let slot = entry(0, "PENDING")?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let [flags, data, names] = channel_pages(slot.number());
    let mut stale = initial.clone();
    stale.channels_mut().set(&entry(63, "SHARED FLAG")?)?;
    let journal = test_journal()?;
    let record = Record {
        identity: SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?),
        action: Action::Channels(plan.exchanges.clone()),
    };
    let mut mock = MockTransport::new();
    begin(&mut mock, &stale, &[data, names, flags]);
    exit(&mut mock);
    begin(&mut mock, &initial, &[data, names, flags]);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let file = journal.create(&record)?;
    radio.verify_mcp_schema_target().await?;
    let _identity = radio.get_serial_information().await?;
    let stale = radio
        .compare_exchange_with_journal(&plan.exchanges, PageSequence::ChannelFlags, Some(&file))
        .await;
    assert!(
        matches!(stale, Err(McpPageExchangeError::Operation{operation, ..})
        if matches!(operation.as_ref(), McpPageExchangeOperationError::CompareMismatch{page, ..} if *page == flags)),
        "stale final flag allowed the journal to proceed"
    );
    drop(file);
    let summary = journal.summary()?.ok_or("missing preflight file")?;
    assert!(!summary.ready, "stale plan marked ready");
    let blocked = journal.recover_if(&mut radio, &summary).await;
    assert!(
        matches!(blocked, Err(RecoveryError::Unconfirmed)),
        "{blocked:?}"
    );
    let read_only = durable_file::LockedFile::new(std::fs::File::open(journal.path())?)?;
    radio.verify_mcp_schema_target().await?;
    let _identity = radio.get_serial_information().await?;
    let failure = radio
        .compare_exchange_with_journal(
            &plan.exchanges,
            PageSequence::ChannelFlags,
            Some(&read_only),
        )
        .await;
    assert!(
        matches!(&failure, Err(McpPageExchangeError::Operation{operation, possibly_written_pages})
        if matches!(operation.as_ref(), McpPageExchangeOperationError::Journal { page, .. } if *page == data)
        && possibly_written_pages.is_empty()),
        "{failure:?}"
    );
    drop(read_only);
    journal.discard_if(&summary)?;
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn journal_reopens_after_rollback_interruption_and_reverses_only_remaining_writes()
-> TestResult {
    use crate::recovery::{RecoveryError, RecoveryJournal, RecoveryOutcome, test_journal};
    let initial = blank()?;
    let slot = entry(0, "LOCAL")?;
    let plan = ChannelPlan::create(&initial, &slot)?;
    let mut expected = initial.clone();
    expected.channels_mut().set(&slot)?;
    let mut partial = expected.clone();
    let [flags, data, names] = channel_pages(slot.number());
    partial.write_region(0x2000, page_bytes(&initial, flags))?;
    let journal = test_journal()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[data, names, flags]);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &expected);
    write(&mut mock, flags, &expected, &expected);
    exit(&mut mock);
    begin(&mut mock, &expected, &[flags, data, names]);
    exit(&mut mock);
    begin(&mut mock, &expected, &[flags, names, data]);
    write(&mut mock, flags, &initial, &initial);
    write(&mut mock, names, &initial, &expected);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let _receipt = plan.apply_journaled(&mut radio, &journal).await?;
    let interrupted = journal.recover(&mut radio).await;
    assert!(
        matches!(
            interrupted,
            Err(RecoveryError::Channels(ChannelProgramError::Exchange(_)))
        ),
        "{interrupted:?}"
    );
    complete(&radio);

    let restarted = RecoveryJournal::new(journal.path());
    let mut mock = MockTransport::new();
    begin(&mut mock, &partial, &[flags, data, names]);
    exit(&mut mock);
    begin(&mut mock, &partial, &[names, data, flags]);
    write(&mut mock, names, &initial, &initial);
    write(&mut mock, data, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    assert_eq!(
        restarted.recover(&mut radio).await?,
        RecoveryOutcome::Restored
    );
    assert_eq!(restarted.inspect()?, None);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn combined_channel_and_group_refresh_uses_one_sparse_session() -> TestResult {
    let mut initial = blank()?;
    let mut live = initial.clone();
    let slot = entry(999, "LAST")?;
    let group = MemoryGroup::new(29)?;
    live.channels_mut().set(&slot)?;
    live.channels_mut()
        .set_group_name(group, &ChannelDisplayName::new("LOCAL")?)?;
    let [flags, data, names] = channel_pages(slot.number());
    let mut mock = MockTransport::new();
    begin(
        &mut mock,
        &live,
        &[flags, data, names, WritableMcpPage::new(0x149)?],
    );
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    initial
        .refresh_channel_and_group_pages(&mut radio, &[slot.number()], &[group, group])
        .await?;
    assert_eq!(initial.as_raw(), live.as_raw());
    complete(&radio);
    Ok(())
}
