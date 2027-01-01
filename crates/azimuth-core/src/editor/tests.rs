//! Memories of a radio with prepared answers.

use super::*;
use crate::script::{EndsAt, Script};
use kenwood_thd75::WritableMcpPage;
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::protocol::programming::{self, ACK, PAGE_SIZE};
use kenwood_thd75::types::ShiftDirection;
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SERIAL: &str = "SYN00001";
const AE: &[u8] = b"AE SYN00001,K01\r";

fn blank() -> Result<MemoryBook, Box<dyn std::error::Error>> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = image.channels_mut();
    for slot in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(slot))?;
    }
    Ok(MemoryBook {
        image: Arc::new(image),
        serial: SerialNumber::new(SERIAL)?,
        undo: None,
    })
}

fn example() -> Result<Arc<MemoryPreview>, Box<dyn std::error::Error>> {
    let book = blank()?;
    let mut form = book.new_memory(1)?;
    form.receive_mhz = "145.106250".to_owned();
    form.name = "HILL".to_owned();
    Ok(book.preview_memory(&form, true)?)
}

#[test]
fn batches_change_only_the_named_memories() -> TestResult {
    let first = example()?;
    let mut book = MemoryBook {
        image: first.after.clone(),
        serial: first.serial.clone(),
        undo: None,
    };
    book.image = book.preview_copy(1, 2)?.after.clone();
    let mut entries = book.memories()?;
    for entry in &mut entries {
        entry.name = if entry.number == 1 { "Pier" } else { "Bay" }.to_owned();
    }
    let edited = book.preview_batch(&MemoryBatch::Edit { entries })?;
    assert_eq!(edited.differences()?.len(), 2);
    book.image = edited.after.clone();
    let missing = MemoryMove {
        source: 1,
        destination: 2,
    };
    assert!(
        book.preview_batch(&MemoryBatch::Move {
            moves: vec![missing]
        })
        .is_err()
    );
    let swap = book.preview_batch(&MemoryBatch::Move {
        moves: vec![
            missing,
            MemoryMove {
                source: 2,
                destination: 1,
            },
        ],
    })?;
    let sorted = book.preview_batch(&MemoryBatch::Sort {
        slots: vec![1, 2],
        order: MemoryOrder::Name,
    })?;
    assert_eq!(swap.differences()?, sorted.differences()?);
    assert_eq!(
        swap.differences()?
            .first()
            .and_then(|d| d.after.as_ref())
            .ok_or("swap")?
            .name,
        "Bay"
    );
    let dedup = book.preview_batch(&MemoryBatch::ResolveDuplicates {
        keep: 1,
        remove: vec![2],
    })?;
    assert_eq!(dedup.differences()?.first().ok_or("deletion")?.number, 2);
    assert!(
        book.preview_batch(&MemoryBatch::Delete { slots: vec![1, 1] })
            .is_err()
    );
    assert!(
        book.preview_batch(&MemoryBatch::Delete { slots: vec![1000] })
            .is_err()
    );
    Ok(())
}

#[test]
fn a_group_name_is_a_change_of_its_own() -> TestResult {
    let book = blank()?;
    assert_eq!(book.group_labels()?.len(), 30);
    let batch = |group| MemoryBatch::RenameGroups {
        labels: vec![GroupLabel {
            group,
            name: "Local".to_owned(),
        }],
    };
    assert!(book.preview_batch(&batch(30)).is_err());
    let edited = book.preview_batch(&batch(29))?;
    assert_eq!(edited.differences()?, []);
    assert_eq!(edited.write_count(), 1);
    assert_eq!(
        edited.group_differences(),
        [GroupLabelDifference {
            group: 29,
            before: String::new(),
            after: "Local".to_owned(),
        }]
    );
    Ok(())
}

#[test]
fn a_directory_fills_empty_memories_and_corrects_named_fields() -> TestResult {
    let csv = concat!(
        "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,Location,County,State,Modes,Digital Access\n",
        "145.100000,144.50000,-,100.0,,W1AW,Example,,,FM ,\n",
        "146.700000,146.10000,-,100.0,,W2AW,Hill,,,FM ,\n",
    );
    let directory = Arc::new(blank()?).repeaters(csv)?;
    let placement = DirectoryPlacement { line: 2, number: 1 };
    let other = DirectoryPlacement { line: 3, number: 2 };
    let preview = directory.preview_import(vec![placement, other])?;
    assert_eq!(preview.differences()?.len(), 2);
    let book = Arc::new(MemoryBook {
        image: Arc::clone(&preview.after),
        serial: preview.serial.clone(),
        undo: None,
    });
    let changed = csv.replace("144.50000,-,100.0", "144.60000,-,103.5");
    let new = book.repeaters(&changed)?;
    assert!(new.preview_import(vec![placement]).is_err());
    let corrections = new.corrections()?;
    let [only] = corrections.as_slice() else {
        return Err("expected a single matched difference".into());
    };
    assert!(only.input_differs && only.tone_differs);
    let selected = DirectoryCorrection {
        number: 1,
        fields: DirectoryFields::Input,
    };
    let fixed = new.preview_corrections(vec![selected])?;
    let remaining = Arc::new(MemoryBook {
        image: Arc::clone(&fixed.after),
        serial: fixed.serial.clone(),
        undo: None,
    })
    .repeaters(&changed)?
    .corrections()?;
    let tone = remaining.first().ok_or("tone must remain unchanged")?;
    assert!(tone.tone_differs && !tone.input_differs);
    Ok(())
}

#[test]
fn a_preview_checks_the_form_and_shows_the_difference() -> TestResult {
    let creation = example()?;
    assert_eq!(creation.write_count(), 3);
    let book = MemoryBook {
        image: Arc::clone(&creation.after),
        serial: creation.serial.clone(),
        undo: None,
    };
    assert!(MemoryRequest::checked("SYN00002", Some(creation)).is_err());
    let mut form = book.memories()?.pop().ok_or("first channel")?;
    assert_eq!(form.receive_mhz, "145.106250");
    assert!(book.preview_memory(&form, true).is_err());
    assert!(book.preview_memory(&form, false).is_err());
    let copy = book.preview_copy(1, 999)?;
    let rows = copy.differences()?;
    assert_eq!(rows.first().ok_or("copied row")?.number, 999);
    assert!(rows.first().ok_or("empty destination")?.before.is_none());
    form.name = "BASE".to_owned();
    let rename = book.preview_memory(&form, false)?;
    form.name.clear();
    assert_eq!(rename.write_count(), 1);
    let changes = rename.differences()?;
    let diff = changes.first().ok_or("rename")?;
    assert_eq!(diff.before.as_ref().ok_or("old name")?.name, "HILL");
    assert_eq!(diff.after.as_ref().ok_or("new name")?.name, "BASE");
    let removal = book.preview_delete(1)?;
    assert!(
        removal
            .differences()?
            .first()
            .ok_or("delete")?
            .after
            .is_none()
    );
    for selection in &form.selections {
        assert!(
            memory_choices(selection.field)
                .iter()
                .any(|item| item.value == selection.value)
        );
    }
    let last = form.selections.pop().ok_or("missing field")?;
    assert!(book.preview_memory(&form, false).is_err());
    form.selections.extend([last, last]);
    assert!(book.preview_memory(&form, false).is_err());
    let _removed = form.selections.pop();
    form.selections.last_mut().ok_or("last field")?.value = u8::MAX;
    assert!(book.preview_memory(&form, false).is_err());
    Ok(())
}

fn select(form: &mut MemoryForm, field: MemoryField, value: u8) {
    for selection in &mut form.selections {
        if selection.field == field {
            selection.value = value;
        }
    }
}

#[test]
fn a_reversed_memory_shows_its_frequencies_without_reverse() -> TestResult {
    let mut book = blank()?;
    let mut form = book.new_memory(1)?;
    form.receive_mhz = "146.940000".to_owned();
    form.transmit_mhz = "0.600000".to_owned();
    select(&mut form, MemoryField::Shift, ShiftDirection::Minus.into());
    select(&mut form, MemoryField::Reverse, 1);
    book.image = book.preview_memory(&form, true)?.after.clone();
    let entry = book.image.channels().get(RegularChannel::new(1)?)?;
    let record = entry.programmed().ok_or("memory 1 is empty")?;
    assert_eq!(record.receive_frequency.as_hz(), 146_340_000, "receives");
    assert_eq!(record.transmit_frequency()?.as_hz(), 146_940_000, "sends");

    let shown = book.memories()?.pop().ok_or("memory 1 is not listed")?;
    assert_eq!(shown, form, "the memory as a form");
    assert_eq!(shown.entry()?, entry, "the form as a memory");

    select(&mut form, MemoryField::Split, 1);
    let refused = book.preview_memory(&form, false);
    assert!(
        matches!(&refused, Err(AutomationError::ChannelOperation { detail })
            if detail.contains("has no reverse")),
        "{:?}",
        refused.err()
    );
    Ok(())
}

fn encoded(
    image: &MemoryImage,
    page: WritableMcpPage,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let (chunks, _) = image.as_raw().as_chunks::<PAGE_SIZE>();
    let bytes = chunks
        .get(usize::from(page.as_raw()))
        .ok_or("missing page")?;
    Ok(programming::build_write_command(page, bytes))
}

fn begin(mock: &mut MockTransport) {
    mock.expect(b"AE\r", AE);
    enter(mock);
}

fn enter(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", AE);
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
}

fn finish(mock: &mut MockTransport) {
    mock.expect(&[programming::EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
}

fn read(mock: &mut MockTransport, image: &MemoryImage, pages: &[u16]) -> TestResult {
    for &raw in pages {
        let page = WritableMcpPage::new(raw)?;
        mock.expect(
            &programming::build_read_command(page.page()),
            encoded(image, page)?,
        );
        mock.expect(&[ACK], &[ACK]);
    }
    Ok(())
}

fn write(mock: &mut MockTransport, image: &MemoryImage, pages: &[u16]) -> TestResult {
    for &raw in pages {
        mock.expect(encoded(image, WritableMcpPage::new(raw)?)?, &[ACK]);
        read(mock, image, &[raw])?;
    }
    Ok(())
}

fn exchange(
    mock: &mut MockTransport,
    before: &MemoryImage,
    after: &MemoryImage,
    order: [u16; 3],
) -> TestResult {
    begin(mock);
    read(mock, before, &order)?;
    write(mock, after, &order)?;
    finish(mock);
    Ok(())
}

#[tokio::test]
async fn reading_memories_reads_only_their_pages() -> TestResult {
    let preview = example()?;
    let mut mock = MockTransport::new();
    begin(&mut mock);
    let pages: Vec<u16> = (0x20..=0x2F)
        .chain(0x40..=0xE6)
        .chain(0x100..=0x13E)
        .chain(0x148..=0x149)
        .collect();
    read(&mut mock, &preview.after, &pages)?;
    finish(&mut mock);
    let mut radio = Radio::new(Script(&mut mock));
    let book = MemoryRequest::checked(SERIAL, None)?
        .execute(&mut radio, &crate::changes::test_journal())
        .await?;
    let first = book.memories()?.pop().ok_or("missing channel")?;
    assert_eq!(first.name, "HILL");
    assert_eq!(first.receive_mhz, "145.106250");
    assert!(book.rollback_preview().is_none());
    radio.disconnect().await?;
    mock.assert_complete();
    mock.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test]
async fn a_change_and_its_undo_read_each_page_back() -> TestResult {
    let preview = example()?;
    let mut mock = MockTransport::new();
    exchange(
        &mut mock,
        &preview.before,
        &preview.after,
        [0x40, 0x100, 0x20],
    )?;
    exchange(
        &mut mock,
        &preview.after,
        &preview.before,
        [0x20, 0x100, 0x40],
    )?;
    let mut radio = Radio::new(Script(&mut mock));
    let journal = crate::changes::test_journal();
    let request = MemoryRequest::checked(SERIAL, Some(preview))?;
    assert!(!request.only_reads(), "`close` must not end it early");
    let edited = request.execute(&mut radio, &journal).await?;
    let ticket = PendingChange::inspect(&journal)?.ok_or("missing persisted change")?;
    assert_eq!(ticket.details().serial, SERIAL);
    assert_eq!(ticket.details().pages, [0x20, 0x40, 0x100]);
    assert!(ticket.details().ready);
    assert_eq!(edited.memories()?.len(), 1);
    let rollback = edited.rollback_preview().ok_or("missing receipt")?;
    let changes = rollback.differences()?;
    let reverse = changes.first().ok_or("missing reverse diff")?;
    assert_eq!(reverse.before.as_ref().ok_or("new slot")?.name, "HILL");
    assert!(reverse.after.is_none());
    let restored = MemoryRequest::checked(SERIAL, Some(rollback))?
        .execute(&mut radio, &journal)
        .await?;
    assert!(journal.inspect()?.is_none());
    assert!(restored.rollback_preview().is_none());
    assert_eq!(restored.memories()?, []);
    radio.disconnect().await?;
    mock.assert_complete();
    mock.assert_reopen_script_complete();
    Ok(())
}

/// Make a change over a connection of an app that has no more time when the
/// radio gets `command`. Return the error and the recovery file.
async fn ended_change(
    preview: Arc<MemoryPreview>,
    mut mock: MockTransport,
    command: &[u8],
) -> Result<(Option<AutomationError>, RecoveryJournal), Box<dyn std::error::Error>> {
    let mut radio = EndsAt::radio(Script(&mut mock), command);
    let journal = crate::changes::test_journal();
    let request = MemoryRequest::checked(SERIAL, Some(preview))?;
    let result = request.execute(&mut radio, &journal).await;
    radio.disconnect().await?;
    mock.assert_complete();
    mock.assert_reopen_script_complete();
    Ok((result.err(), journal))
}

#[tokio::test(start_paused = true)]
async fn a_change_that_ends_early_names_its_pages_and_keeps_its_file() -> TestResult {
    let preview = example()?;
    let mut mock = MockTransport::new();
    begin(&mut mock);
    read(&mut mock, &preview.before, &[0x40, 0x100, 0x20])?;
    write(&mut mock, &preview.after, &[0x40, 0x100])?;
    finish(&mut mock);
    let second = encoded(&preview.after, WritableMcpPage::new(0x100)?)?;

    let (error, journal) = ended_change(preview, mock, &second).await?;

    assert_eq!(
        error,
        Some(AutomationError::EndedEarly {
            changed_pages: vec![0x40, 0x100],
        })
    );
    let change = PendingChange::inspect(&journal)?.ok_or("no way back")?;
    assert!(change.details().ready, "it can be restored");
    let _kept = change.discard()?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_change_that_ends_before_its_first_write_leaves_no_file() -> TestResult {
    let preview = example()?;
    let mut mock = MockTransport::new();
    begin(&mut mock);
    read(&mut mock, &preview.before, &[0x40])?;
    finish(&mut mock);
    let first = programming::build_read_command(WritableMcpPage::new(0x40)?.page());

    let (error, journal) = ended_change(preview, mock, &first).await?;

    let nothing_changed = AutomationError::EndedEarly {
        changed_pages: Vec::new(),
    };
    assert_eq!(error, Some(nothing_changed));
    assert!(PendingChange::inspect(&journal)?.is_none());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_restoration_that_ends_early_can_be_repeated() -> TestResult {
    let preview = example()?;
    let (before, after) = (Arc::clone(&preview.before), Arc::clone(&preview.after));
    let mut mock = MockTransport::new();
    exchange(&mut mock, &before, &after, [0x40, 0x100, 0x20])?;
    // It first finds out how much of the change is in the radio.
    enter(&mut mock);
    read(&mut mock, &after, &[0x20, 0x40, 0x100])?;
    finish(&mut mock);
    enter(&mut mock);
    read(&mut mock, &after, &[0x20, 0x100, 0x40])?;
    write(&mut mock, &before, &[0x20])?;
    finish(&mut mock);
    let first = encoded(&before, WritableMcpPage::new(0x20)?)?;
    let mut radio = EndsAt::radio(Script(&mut mock), &first);
    let journal = crate::changes::test_journal();
    let _changed = MemoryRequest::checked(SERIAL, Some(preview))?
        .execute(&mut radio, &journal)
        .await?;
    let change = PendingChange::inspect(&journal)?.ok_or("no way back")?;

    let result = change.restore(&mut radio).await;

    assert_eq!(
        result.err(),
        Some(AutomationError::EndedEarly {
            changed_pages: vec![0x20],
        })
    );
    change.verify(&journal)?;
    let _kept = change.discard()?;
    radio.disconnect().await?;
    mock.assert_complete();
    mock.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_read_ends_early_after_its_page() -> TestResult {
    let preview = example()?;
    let mut mock = MockTransport::new();
    begin(&mut mock);
    read(&mut mock, &preview.after, &[0x20, 0x21])?;
    finish(&mut mock);
    let second = programming::build_read_command(WritableMcpPage::new(0x21)?.page());
    let mut radio = EndsAt::radio(Script(&mut mock), &second);

    let result = MemoryRequest::checked(SERIAL, None)?
        .execute(&mut radio, &crate::changes::test_journal())
        .await;

    assert_eq!(
        result.err(),
        Some(AutomationError::EndedEarly {
            changed_pages: Vec::new(),
        })
    );
    radio.disconnect().await?;
    mock.assert_complete();
    mock.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test]
async fn another_radio_is_refused_before_the_programming_mode() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", b"AE SYN00002,K01\r");
    let mut radio = Radio::new(Script(&mut mock));
    let result = MemoryRequest::checked(SERIAL, Some(example()?))?
        .execute(&mut radio, &crate::changes::test_journal())
        .await;
    assert!(matches!(
        result,
        Err(AutomationError::ChannelOperation { .. })
    ));
    radio.disconnect().await?;
    mock.assert_complete();
    Ok(())
}
