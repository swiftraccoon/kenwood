//! Tests of `channel`: previews, writes with their journal, and undoing them.

use super::*;
use crate::command::CommandError;
use crate::programming_script::{AE, Script, begin, exit, identify, read, write, write_command};
use crate::signals::routed_signal;
use crate::signals::tests::SIGNAL_TEST_LOCK;

use std::time::Duration;

use cli_console::Signal;
use kenwood_thd75::protocol::programming::{ACK, PAGE_SIZE, TOTAL_SIZE, build_read_command};
use kenwood_thd75::types::{
    ChannelDisplayName, Frequency, MemoryChannelBand, MemoryGroup, StoredChannel,
};
use kenwood_thd75::{McpPage, RegularChannel, WritableMcpPage};
use kenwood_transport::{MockTransport, TransportError};

fn blank() -> AppResult<MemoryImage> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = image.channels_mut();
    for slot in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(slot))?;
    }
    Ok(image)
}

fn creation() -> AppResult<(Editor, MemoryImage, MemoryImage)> {
    let before = blank()?;
    let mut record = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
    record.receive_frequency = Frequency::new(145_000_000);
    let entry = ChannelEntry::new_programmed(
        RegularChannel::new(0)?,
        ChannelDisplayName::new("LOCAL")?,
        record,
        MemoryChannelBand::Vhf,
        MemoryGroup::new(0)?,
        false,
    )?;
    let mut after = before.clone();
    after.channels_mut().set(&entry)?;
    let editor = Editor {
        image: Some(before.clone()),
        pending: Some(ChannelPlan::create(&before, &entry)?),
        ..Editor::simulated()
    };
    Ok((editor, before, after))
}

fn slot_pages() -> AppResult<[WritableMcpPage; 3]> {
    Ok([
        WritableMcpPage::new(0x40)?,
        WritableMcpPage::new(0x100)?,
        WritableMcpPage::new(0x20)?,
    ])
}

#[tokio::test]
async fn snapshot_requires_the_retained_identity_before_reading_or_creating_a_file() -> AppResult<()>
{
    let path = std::env::temp_dir().join(format!("thd75-identity-{}.bin", std::process::id()));
    assert!(!path.try_exists()?, "test path already in use");
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", AE);
    identify(&mut mock, b"AE SYN00002,K01\r");
    let (script, mut radio) = Script::radio(mock);
    let _identity = radio.get_serial_information().await?;
    let signals = SignalRouter::default();
    let mut editor = Editor::default();
    let args = ["snapshot", path.to_str().ok_or("test path is UTF-8")?];
    let result = editor.run(&mut radio, &args, &signals).await;
    assert!(
        matches!(result, Err(CommandError::SessionEnds(_))),
        "mismatched identity must stop the session: {result:?}"
    );
    assert!(
        !path.try_exists()?,
        "snapshot file created before identity proof"
    );
    assert!(
        radio.cat_recovery_required(),
        "identity mismatch left the connection usable"
    );
    script.complete().await;
    Ok(())
}

#[tokio::test]
async fn snapshot_refuses_an_existing_file_before_contacting_the_radio() -> AppResult<()> {
    let path = std::env::temp_dir().join(format!("thd75-taken-{}.bin", std::process::id()));
    std::fs::write(&path, b"an earlier backup")?;
    let (script, mut radio) = Script::radio(MockTransport::new());
    let mut guard = SignalRouter::default().begin_critical()?;
    let result = Editor::default()
        .snapshot(&mut radio, &path, &mut guard)
        .await;
    let kept = std::fs::read(&path)?;
    std::fs::remove_file(&path)?;
    let error = result.err().ok_or("an existing file was accepted")?;
    let reason = error
        .downcast_ref::<durable_file::Error>()
        .map(durable_file::Error::kind);
    assert_eq!(
        reason,
        Some(std::io::ErrorKind::AlreadyExists),
        "the file is the reason, not the radio: {error}"
    );
    assert_eq!(kept, b"an earlier backup", "the existing file changed");
    script.complete().await;
    Ok(())
}

/// A path as it is typed.
fn word(path: &Path) -> String {
    let path = path.display().to_string();
    path.replace('%', "%25").replace(' ', "%20")
}

#[test]
fn names_of_files_can_have_spaces() -> AppResult<()> {
    let directory = std::env::temp_dir().join(format!("thd75 spaces {}", std::process::id()));
    let backup = directory.join("my old.bin");
    std::fs::create_dir(&directory)?;
    std::fs::write(&backup, blank()?.as_raw())?;
    let (file, folder) = (word(&backup), word(&directory));
    let mut editor = Editor::default();
    let results = [
        &["load", &file][..],
        &["restore", &file, "42"],
        &["history", &folder],
        &["history", &folder, "42"],
        &["recover", &file],
    ]
    .map(|words| editor.offline(words).map_err(|error| error.to_string()));
    std::fs::remove_file(&backup)?;
    std::fs::remove_dir(&directory)?;
    let nothing_to_recover = Err("No change stopped halfway.".to_owned());
    assert_eq!(
        results,
        [Ok(()), Ok(()), Ok(()), Ok(()), nothing_to_recover]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_backup_has_the_whole_image_and_is_for_its_user_alone() -> AppResult<()> {
    let mut raw = vec![0; TOTAL_SIZE];
    for (number, bytes) in (0_u16..).zip(raw.chunks_mut(PAGE_SIZE)) {
        bytes.fill(u8::try_from(number % 251)?);
    }
    let directory = std::env::temp_dir().join(format!("thd75 backups {}", std::process::id()));
    let (file, folder) = (word(&directory.join("my backup.bin")), word(&directory));
    for words in [["snapshot", &file], ["archive", &folder]] {
        let mut mock = MockTransport::new();
        identify(&mut mock, AE);
        mock.expect(b"0M PROGRAM\r", b"0M\r");
        for (number, bytes) in (0_u16..).zip(raw.chunks(PAGE_SIZE)) {
            let request = build_read_command(McpPage::new(number)?);
            let (_command, address) = request.split_first().ok_or("an empty request")?;
            mock.expect(&request, [b"W", address, bytes].concat());
            mock.expect(&[ACK], &[ACK]);
        }
        exit(&mut mock);
        std::fs::create_dir(&directory)?;
        let (script, mut radio) = Script::radio(mock);
        let mut editor = Editor::default();
        let signals = SignalRouter::default();
        editor.run(&mut radio, &words, &signals).await?;
        script.complete().await;

        let files = std::fs::read_dir(&directory)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        let [path] = files.as_slice() else {
            return Err(format!("{words:?}: not one file, but {files:?}").into());
        };
        let saved = std::fs::read(path)?;
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::metadata(path)?.permissions().mode() & 0o777
        };
        std::fs::remove_file(path)?;
        std::fs::remove_dir(&directory)?;
        #[cfg(unix)]
        assert_eq!(mode, 0o600, "{words:?}: others can use the backup");
        assert!(saved == raw, "{words:?}: the backup differs from the radio");
        assert!(
            editor.current()?.as_raw() == raw,
            "{words:?}: the loaded image differs from the radio"
        );
    }
    Ok(())
}

/// A radio that takes time for its answers. Somebody presses Ctrl-C when it
/// gets the command `at`.
struct Interrupted {
    script: Script,
    at: Vec<u8>,
    signals: SignalRouter,
}

impl Transport for Interrupted {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        if bytes == self.at {
            self.signals.route(Signal::Interrupt);
        }
        self.script.write(bytes).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        tokio::time::sleep(Duration::from_millis(1)).await;
        self.script.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.script.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.script.reopen().await
    }
}

#[tokio::test(start_paused = true)]
async fn a_signal_ends_a_backup_after_the_page() -> AppResult<()> {
    let _test_lock = SIGNAL_TEST_LOCK.lock().await;
    let directory = std::env::temp_dir().join(format!("thd75 ended {}", std::process::id()));
    let (file, folder) = (word(&directory.join("ended.bin")), word(&directory));
    let (first, second) = (WritableMcpPage::new(0)?, WritableMcpPage::new(1)?);
    for words in [["snapshot", &file], ["archive", &folder]] {
        *routed_signal() = None;
        let mut mock = MockTransport::new();
        begin(&mut mock, &blank()?, &[first, second])?;
        exit(&mut mock);
        let (script, _radio) = Script::radio(mock);
        let signals = SignalRouter::default();
        let mut radio = Radio::new(Interrupted {
            script: script.clone(),
            at: build_read_command(second.page()).to_vec(),
            signals: signals.clone(),
        });
        std::fs::create_dir(&directory)?;
        let mut editor = Editor::default();
        let result = editor.run(&mut radio, &words, &signals).await;
        let routed = routed_signal().take();
        let left = std::fs::read_dir(&directory)?.count();
        std::fs::remove_dir_all(&directory)?;

        script.complete().await;
        let Err(CommandError::SessionEnds(error)) = result else {
            return Err(format!("{words:?}: the session goes on: {result:?}").into());
        };
        assert_eq!(error.to_string(), "interrupt signal received", "{words:?}");
        assert_eq!(routed, Some(Signal::Interrupt), "the exit code names it");
        assert!(editor.image.is_none(), "{words:?}: a backup is loaded");
        assert!(
            !radio.cat_recovery_required(),
            "{words:?}: the radio does not take commands"
        );
        assert_eq!(left, 0, "{words:?}: a part of a backup is left");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn apply_and_rollback_require_the_same_radio_and_consume_the_preview() -> AppResult<()> {
    let (mut editor, before, after) = creation()?;
    let pages = slot_pages()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &before, &pages)?;
    write(&mut mock, &after, &pages)?;
    exit(&mut mock);
    let reverse = pages.into_iter().rev().collect::<Vec<_>>();
    let [data, names, flags] = pages;
    begin(&mut mock, &after, &[flags, data, names])?;
    exit(&mut mock);
    begin(&mut mock, &after, &reverse)?;
    write(&mut mock, &before, &reverse)?;
    exit(&mut mock);
    let (script, mut radio) = Script::radio(mock);
    let signals = SignalRouter::default();
    editor.run(&mut radio, &["preview"], &signals).await?;
    editor.run(&mut radio, &["apply"], &signals).await?;
    assert_eq!(editor.current()?.as_raw(), after.as_raw());
    assert!(
        editor.apply(&mut radio).await.is_err(),
        "preview was replayable"
    );
    let mut other = MockTransport::new();
    identify(&mut other, b"AE SYN00002,K01\r");
    let (other_script, mut other_radio) = Script::radio(other);
    assert!(
        editor.rollback(&mut other_radio).await.is_err(),
        "wrong radio accepted"
    );
    other_script.complete().await;
    editor.run(&mut radio, &["rollback"], &signals).await?;
    assert_eq!(editor.current()?.as_raw(), before.as_raw());
    assert!(
        editor.rollback(&mut radio).await.is_err(),
        "rollback was replayable"
    );
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn partial_write_requires_a_consistent_snapshot_before_rollback() -> AppResult<()> {
    let (mut editor, before, after) = creation()?;
    let [data, names, flags] = slot_pages()?;
    let mut partial = before.clone();
    partial.write_region(
        0x4000,
        after.read_region(0x4000, PAGE_SIZE).ok_or("data page")?,
    )?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &before, &[data, names, flags])?;
    write(&mut mock, &after, &[data])?;
    mock.expect(write_command(&after, names)?, &[ACK]);
    read(&mut mock, &before, names)?;
    exit(&mut mock);
    begin(&mut mock, &partial, &[flags, data, names])?;
    exit(&mut mock);
    begin(&mut mock, &partial, &[data, flags, names])?;
    write(&mut mock, &before, &[data])?;
    exit(&mut mock);
    let (script, mut radio) = Script::radio(mock);
    assert!(
        editor.apply(&mut radio).await.is_err(),
        "failed readback accepted"
    );
    assert!(editor.current().is_err(), "partial image kept as current");
    assert!(
        editor.rollback(&mut radio).await.is_err(),
        "rollback guessed an outcome"
    );
    assert!(editor.recover(after).is_err(), "unwritten flags accepted");
    editor.recover(partial)?;
    editor.rollback(&mut radio).await?;
    assert_eq!(editor.current()?.as_raw(), before.as_raw());
    script.complete().await;
    Ok(())
}

#[tokio::test]
async fn an_error_names_the_journal_only_if_there_is_one() -> AppResult<()> {
    let path = std::env::temp_dir().join(format!("thd75-no-folder-{}", std::process::id()));
    std::fs::write(&path, b"not a journal")?;
    // One journal stands where a file is, the other is left from before.
    let mut errors = Vec::new();
    for journal in [path.join("channels.journal"), path.clone()] {
        let mut mock = MockTransport::new();
        identify(&mut mock, AE);
        let (_script, mut radio) = Script::radio(mock);
        let mut editor = creation()?.0;
        editor.journal = Journal::at(journal);
        errors.push(editor.apply(&mut radio).await.map_err(|e| e.to_string()));
    }
    std::fs::remove_file(&path)?;
    let [Err(impossible), Err(pending)] = errors.as_slice() else {
        return Err(format!("written without a journal: {errors:?}").into());
    };
    assert!(
        impossible.starts_with("the journal cannot be used: "),
        "{impossible}"
    );
    assert!(!impossible.contains("channel journal"), "{impossible}");
    assert_eq!(
        pending,
        "the journal of an earlier change is still there; finish that change first. \
         Use channel journal to review the pending change."
    );
    Ok(())
}

#[tokio::test]
async fn invalid_replacements_cancel_previous_previews_before_io() -> AppResult<()> {
    let (mut editor, before, _) = creation()?;
    let (script, mut radio) = Script::radio(MockTransport::new());
    assert!(editor.offline(&["delete", "1000"]).is_err(), "out of range");
    assert!(editor.pending.is_none(), "stale preview retained");
    assert!(
        editor.apply(&mut radio).await.is_err(),
        "missing preview applied"
    );
    assert_eq!(editor.current()?.as_raw(), before.as_raw());
    script.complete().await;
    Ok(())
}

#[test]
fn typed_edits_preserve_other_settings_and_require_an_unoccupied_destination() -> AppResult<()> {
    use kenwood_thd75::types::{
        ChannelMode, CrossToneType, DigitalSquelchType, FineStep, ShiftDirection, StepSize,
        ToneMode,
    };

    let mut image = blank()?;
    let slot = RegularChannel::new(999)?;
    let create = [
        "create",
        "999",
        "hz=145100000",
        "band=vhf",
        "name=City%20Park",
        "group=29",
        "lockout=on",
        "mode=dv",
        "shift=minus",
        "offset=600000",
        "rx-step=6250",
        "tx-step=12500",
        "fine=on",
        "fine-step=500",
        "reverse=on",
        "signaling=cross",
        "tone=88.5",
        "ctcss=100.0",
        "dcs=D023",
        "cross=d/c",
        "digital=code",
        "code=42",
        "ur=CQCQCQ",
        "rpt1=W1AW%20%20%20B",
        "rpt2=W1AW%20%20%20G",
    ];
    let plan = preview(&image, &create)?.ok_or("creation")?;
    assert!(
        !image.channels().is_used(slot)?,
        "preview modified the image"
    );
    plan.apply_to_image(&mut image)?;
    assert!(preview(&image, &create).is_err(), "occupied destination");
    let entry = image.channels().get(slot)?;
    assert_eq!(entry.name().as_str(), "City Park");
    assert_eq!(entry.flag().scan_lockout(), Some(true));
    assert_eq!(entry.flag().group(), Some(MemoryGroup::new(29)?));
    let record = entry.programmed().ok_or("programmed slot")?;
    assert_eq!(record.mode, ChannelMode::Dv);
    // The words describe the channel without reverse, which then exchanges.
    assert_eq!(record.receive_frequency.as_hz(), 144_500_000);
    assert_eq!(record.transmit_frequency()?.as_hz(), 145_100_000);
    assert_eq!(record.transmit_offset_or_frequency.as_hz(), 600_000);
    assert_eq!(record.shift, ShiftDirection::Minus);
    assert_eq!(record.receive_step, StepSize::Hz6250);
    assert_eq!(record.transmit_step, StepSize::Hz12500);
    assert_eq!(record.fine_step, FineStep::Hz500);
    assert!(
        record.fine_tuning && record.reverse(),
        "tuning switches lost"
    );
    assert_eq!(record.tone_mode, ToneMode::CrossTone);
    assert_eq!(record.cross_tone.tone_type(), CrossToneType::DcsCtcss);
    assert_eq!(record.tone_code.as_raw(), 8);
    assert_eq!(record.ctcss_code.as_raw(), 12);
    assert_eq!(record.dcs_code.code(), 23);
    assert_eq!(record.digital_squelch, DigitalSquelchType::CodeSquelch);
    assert_eq!(record.digital_squelch_code.as_raw(), 42);
    assert_eq!(record.rpt1.as_str(), "W1AW   B");
    assert_eq!(record.rpt2.as_str(), "W1AW   G");
    let split = ["edit", "999", "tx=145800000", "reverse=off"];
    assert!(
        preview(&image, &split[..3]).is_err(),
        "a split of a channel that stays reversed"
    );
    let plan = preview(&image, &split)?.ok_or("split")?;
    plan.apply_to_image(&mut image)?;
    let mut expected = record.clone();
    expected.set_reverse(false)?;
    assert_eq!(expected.receive_frequency.as_hz(), 145_100_000);
    expected.split = true;
    expected.shift = ShiftDirection::Simplex;
    expected.transmit_offset_or_frequency = Frequency::new(145_800_000);
    assert_eq!(image.channels().get(slot)?.programmed(), Some(&expected));
    let copy = preview(&image, &["copy", "999", "2"])?.ok_or("copy")?;
    copy.apply_to_image(&mut image)?;
    let delete = preview(&image, &["delete", "999"])?.ok_or("delete")?;
    delete.apply_to_image(&mut image)?;
    assert!(!image.channels().is_used(slot)?, "deletion failed");
    assert_eq!(
        image.channels().get(RegularChannel::new(2)?)?.programmed(),
        Some(&expected)
    );
    Ok(())
}

#[test]
fn reject_invalid_fields_and_conflicting_transmit_settings() -> AppResult<()> {
    let (_, _, image) = creation()?;
    for fields in [
        &["edit", "0"][..],
        &["create", "1", "band=vhf"],
        &["create", "1", "hz=145000000"],
        &["create", "1", "band=vhf", "hz=0"],
        &["edit", "0", "tx=145000000", "shift=plus"],
        &["edit", "0", "tx=145000000", "offset=0"],
        &["edit", "0", "name=one", "name=two"],
        &["edit", "0", "group=30"],
        &["edit", "0", "lockout=maybe"],
        &["edit", "0", "unknown=value"],
        &["edit", "0", "rx-step=6000"],
        &["edit", "0", "ctcss=1750"],
        &["edit", "0", "tone=D023"],
        &["edit", "0", "dcs=100.0"],
        &["delete", "0", "1"],
        &["copy", "0", "0"],
    ] {
        assert!(preview(&image, fields).is_err(), "accepted {fields:?}");
    }
    Ok(())
}

#[test]
fn batch_import_and_selective_corrections_preserve_the_other_fields() -> AppResult<()> {
    use kenwood_thd75::memory::repeaterbook::RepeaterBook;
    use kenwood_thd75::types::{ShiftDirection, ToneMode};

    let export = concat!(
        "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
        "Location,County,State,Modes,Digital Access\n",
        "145.1,144.5,-,100.0,,W1AW,Example,,,FM,\n",
        "443,448,+,88.5,CSQ,W2AW,Example,,,FM,\n"
    );
    let path = std::env::temp_dir().join(format!("thd75-list-{}.csv", std::process::id()));
    std::fs::write(&path, export)?;
    let list = path.to_str().ok_or("the path of the list is no text")?;
    let mut image = blank()?;
    apply_preview(&mut image, &["import", list, "2=5", "3=7"])?;
    let occupied = preview(&image, &["import", list, "2=5"]);
    let repeated = preview(&blank()?, &["import", list, "2=5", "3=5"]);
    let five = RegularChannel::new(5)?;
    let seven = RegularChannel::new(7)?;
    let simplex = [
        "bulk",
        "5",
        "7",
        "shift=simplex",
        "offset=0",
        "signaling=off",
    ];
    apply_preview(&mut image, &simplex)?;
    apply_preview(&mut image, &["correct", list, "5=input", "7=tone"])?;
    let twice = preview(&image, &["correct", list, "5=tone", "5=input"]);
    let mut corrected = image.clone();
    apply_preview(&mut corrected, &["correct", list, "5=both", "7=both"])?;
    let mut without_backup = Editor::default();
    let rows = without_backup.offline(&["rows", list]);
    let compared = without_backup.offline(&["compare", list]);
    std::fs::remove_file(&path)?;

    assert!(rows.is_ok(), "a list needs no backup: {rows:?}");
    assert!(compared.is_err(), "there is nothing to compare with");
    assert!(occupied.is_err(), "the channel is in use");
    assert!(repeated.is_err(), "one channel for two repeaters");
    assert!(twice.is_err(), "two corrections of one channel");
    let first = image.channels().get(five)?;
    let second = image.channels().get(seven)?;
    let a = first.programmed().ok_or("first channel")?;
    let b = second.programmed().ok_or("second channel")?;
    assert_eq!(a.shift, ShiftDirection::Minus);
    assert_eq!(a.transmit_offset_or_frequency.as_hz(), 600_000);
    assert_eq!(a.tone_mode, ToneMode::Off);
    assert_eq!(b.shift, ShiftDirection::Simplex);
    assert_eq!(b.tone_mode, ToneMode::Tone);
    assert_eq!(b.tone_code.as_raw(), 8);
    assert!(
        RepeaterBook::parse(export)?
            .compare(&corrected)?
            .iter()
            .all(|c| !c.input_differs() && !c.tone_differs()),
        "differences remain"
    );
    Ok(())
}

fn preview(image: &MemoryImage, args: &[&str]) -> AppResult<Option<ChannelPlan>> {
    super::preview(&parse(args)?, image)
}

fn apply_preview(image: &mut MemoryImage, args: &[&str]) -> AppResult<()> {
    preview(image, args)?
        .ok_or("missing batch preview")?
        .apply_to_image(image)?;
    Ok(())
}

#[test]
fn management_commands_preview_only_the_explicit_slot_selection() -> AppResult<()> {
    let mut image = creation()?.2;
    apply_preview(&mut image, &["move", "0", "7"])?;
    assert!(
        !image.channels().is_used(RegularChannel::new(0)?)?,
        "move vacates the source"
    );
    apply_preview(&mut image, &["copy", "7", "8"])?;
    apply_preview(&mut image, &["copy", "7", "11"])?;
    apply_preview(&mut image, &["edit", "7", "name=ZULU"])?;
    apply_preview(&mut image, &["reorder", "7=8", "8=11", "11=7"])?;
    let [seven, eight, eleven] = [7, 8, 11].map(RegularChannel::new);
    let (seven, eight, eleven) = (seven?, eight?, eleven?);
    assert_eq!(image.channels().name(eight)?.as_str(), "ZULU");
    apply_preview(&mut image, &["sort", "name", "7-8,11"])?;
    assert_eq!(image.channels().name(eleven)?.as_str(), "ZULU");
    apply_preview(&mut image, &["bulk", "7-8", "11", "group=29", "lockout=on"])?;
    for slot in [seven, eight, eleven] {
        let flag = image.channels().flag(slot)?;
        assert_eq!(flag.group(), Some(MemoryGroup::new(29)?));
        assert_eq!(flag.scan_lockout(), Some(true));
    }
    assert!(
        preview(&image, &["duplicates"])?.is_none(),
        "listing cannot arm writes"
    );
    apply_preview(&mut image, &["resolve", "keep", "8", "remove", "7"])?;
    assert_eq!(image.channels().count()?, 2);
    assert!(image.channels().is_used(eight)?, "keeper retained");
    assert!(
        image.channels().is_used(eleven)?,
        "unselected duplicate retained"
    );
    apply_preview(&mut image, &["delete", "8,11"])?;
    assert_eq!(image.channels().count()?, 0);
    Ok(())
}

#[test]
fn wrong_words_are_told_before_a_file_is_opened() -> AppResult<()> {
    let missing = "nosuch-directory/nosuch-file";
    for (words, expected) in [
        (&["nosuch"][..], "\"nosuch\"; see help channel"),
        (&["import", missing], "import list.csv 2=42"),
        (&["restore", missing, "42-41"], "must ascend"),
    ] {
        let error = parse(words)
            .err()
            .ok_or_else(|| format!("{words:?} are taken"))?
            .to_string();
        assert!(error.contains(expected), "{words:?}: {error}");
    }
    for words in [
        &["rows", missing][..],
        &["compare", missing],
        &["import", missing, "2=42"],
        &["restore", missing, "42"],
    ] {
        let error = preview(&blank()?, words)
            .err()
            .ok_or_else(|| format!("{words:?}: there is no such file"))?
            .to_string();
        assert!(error.contains(missing), "{words:?}: {error}");
    }
    Ok(())
}

#[test]
fn malformed_batches_disarm_prior_previews_without_changing_the_image() -> AppResult<()> {
    let original = creation()?.2;
    let mut editor = Editor {
        image: Some(original.clone()),
        ..Editor::default()
    };
    for args in [
        &["move", "0", "1000"][..],
        &["reorder", "0=1", "0=3"],
        &["bulk", "0", "1", "lockout=on"],
        &["bulk", "0", "lockout=no"],
        &["bulk", "0", "group=30"],
        &["bulk", "group=1"],
        &["delete", "0-1,1"],
        &["delete", "0,0"],
        &["delete", "1-0"],
        &["delete", "0,"],
        &["sort", "bad", "0"],
        &["group", "0=one", "0=two"],
        &["group", "30=bad"],
        &["resolve", "keep", "0", "remove", "0"],
        &["resolve", "keep", "0", "remove"],
    ] {
        editor.offline(&["move", "0", "42"])?;
        assert!(editor.pending.is_some(), "valid preview missing");
        assert!(editor.offline(args).is_err(), "{args:?}");
        assert!(editor.pending.is_none(), "stale write after {args:?}");
        assert_eq!(editor.current()?.as_raw(), original.as_raw());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn group_only_preview_can_apply_and_rollback_the_exact_name_page() -> AppResult<()> {
    let before = blank()?;
    let mut after = before.clone();
    let group = MemoryGroup::new(29)?;
    after
        .channels_mut()
        .set_group_name(group, &ChannelDisplayName::new("City Park")?)?;
    let mut editor = Editor {
        image: Some(before.clone()),
        ..Editor::simulated()
    };
    let page = [WritableMcpPage::new(0x149)?];
    let mut mock = MockTransport::new();
    begin(&mut mock, &before, &page)?;
    write(&mut mock, &after, &page)?;
    exit(&mut mock);
    begin(&mut mock, &after, &page)?;
    exit(&mut mock);
    begin(&mut mock, &after, &page)?;
    write(&mut mock, &before, &page)?;
    exit(&mut mock);
    let (script, mut radio) = Script::radio(mock);
    editor.offline(&["groups"])?;
    assert!(editor.pending.is_none(), "listing groups armed a write");
    editor.offline(&["group", "29=City%20Park"])?;
    editor.offline(&["preview"])?;
    assert_eq!(editor.current()?.as_raw(), before.as_raw());
    editor.apply(&mut radio).await?;
    assert_eq!(editor.current()?.as_raw(), after.as_raw());
    editor.undo = None;
    editor.journal.reviewed = None;
    assert!(
        editor.rollback(&mut radio).await.is_err(),
        "unreviewed restart wrote pages"
    );
    editor.offline(&["journal"])?;
    editor.rollback(&mut radio).await?;
    assert!(editor.current().is_err(), "stale image after restart");
    script.complete().await;
    apply_preview(&mut after, &["group", "29="])?;
    assert_eq!(after.as_raw(), before.as_raw());
    Ok(())
}

#[test]
fn archive_name_uses_a_new_utc_stamped_raw_file_in_the_requested_directory() -> AppResult<()> {
    let directory = std::env::temp_dir();
    let path = backup::archive_path(&directory)?;
    assert_eq!(path.parent(), Some(directory.as_path()));
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("archive file name")?;
    assert!(
        filename.starts_with("TH-D75-") && filename.ends_with("Z.bin"),
        "{filename}"
    );
    assert!(!path.try_exists()?, "choosing a name created a file");
    assert!(
        backup::archive_path(&path).is_err(),
        "missing directory accepted"
    );
    Ok(())
}

#[test]
fn the_destinations_in_the_help_can_be_stored() -> AppResult<()> {
    let image = creation()?.2;
    let help = crate::help_text::topic("urcall").ok_or("urcall has no help")?;
    let mut stored = Vec::new();
    for line in help.lines() {
        let Some(example) = line.strip_prefix("channel edit 42 ") else {
            continue;
        };
        let field = example.split(' ').next().ok_or("no field")?;
        let plan = preview(&image, &["edit", "0", field])?.ok_or("no change")?;
        let [change] = plan.changes() else {
            return Err("an example changes one channel".into());
        };
        let record = change.after().programmed().ok_or("an empty channel")?;
        stored.push(record.ur_call.as_str().to_owned());
    }
    assert_eq!(stored, ["CQCQCQ", "REF030CL", "       U"]);
    Ok(())
}
