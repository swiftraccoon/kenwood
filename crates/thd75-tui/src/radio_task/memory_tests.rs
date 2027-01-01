//! Changes of the memory with a scripted radio, and what then becomes of the
//! copy on the screen and on the disk.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kenwood_thd75::memory::channel_plan::{ChannelPlan, ChannelProgramError};
use kenwood_thd75::memory::{ChannelEntry, MemoryImage};
use kenwood_thd75::protocol::programming::{
    ACK, ENTER_PROGRAMMING, ENTER_RESPONSE, EXIT, PAGE_SIZE, TOTAL_SIZE, build_read_command,
    build_write_command,
};
use kenwood_thd75::recovery::{RecoveryError, RecoveryJournal};
use kenwood_thd75::{RegularChannel, WritableMcpPage};
use kenwood_transport::MockTransport;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::dashboard_tests::Script;
use super::*;
use crate::app::{App, SettingRow, mcp_settings};
use crate::cache::StoredCopy;
use crate::cache::tests::stored_copy;
use crate::editor::{Prompt, Sheet, preview};
use crate::event::{EventHandler, command_channel};
use crate::session::{self, Failure, RunFailure};
use crate::settings_edit::SettingsEdit;

type TestResult = Result<(), Failure>;

fn press(app: &mut App, key: KeyCode) {
    let _redraw = app.update(Message::Key(KeyEvent::new(key, KeyModifiers::NONE)));
}

/// Read a memory of zeros, store the copy and turn the key beep on. Returns
/// what the radio has to do for it.
fn change_key_beep(copy: &StoredCopy) -> Result<(App, Box<SettingsEdit>), Failure> {
    let (feedback, _messages) = mpsc::unbounded_channel();
    let (sender, mut commands) = command_channel(feedback);
    let mut app = App::new("script".into(), Some(copy.clone()));
    app.connected = true;
    app.cmd_tx = Some(sender);
    let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let _redraw = app.update(Message::McpReadComplete(image));
    press(&mut app, KeyCode::Char('S'));
    app.settings_mcp_index = mcp_settings()
        .iter()
        .position(|row| *row == SettingRow::KeyBeep)
        .ok_or("no row for the key beep")?;
    press(&mut app, KeyCode::Enter);
    match commands.try_recv()? {
        RadioCommand::ApplySetting(edit) => Ok((app, edit)),
        other => Err(format!("not a setting: {other:?}").into()),
    }
}

/// What the copy on the screen and the stored one say about the key beep.
fn key_beep(app: &App, copy: &StoredCopy) -> Result<(Option<bool>, Option<bool>), Failure> {
    let value =
        |image: Option<&MemoryImage>| image.map(|image| image.settings().key_beep()).transpose();
    let next_session = App::new("script".into(), Some(copy.clone()));
    Ok((
        value(app.confirmed_image())?,
        value(next_session.confirmed_image())?,
    ))
}

fn identify(mock: &mut MockTransport, firmware: &[u8]) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", firmware);
}

fn page_answer(mock: &mut MockTransport, page: WritableMcpPage, bytes: &[u8; PAGE_SIZE]) {
    mock.expect(
        &build_read_command(page.page()),
        build_write_command(page, bytes),
    );
    mock.expect(&[ACK], &[ACK]);
}

fn leave_programming_mode(mock: &mut MockTransport) {
    mock.expect(&[EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
}

/// Let the radio task write the setting to the scripted radio, and the program
/// take in its messages. Returns the message on the screen.
async fn write_setting(
    app: &mut App,
    edit: Box<SettingsEdit>,
    mock: MockTransport,
) -> Result<String, Failure> {
    let script = Script::new(mock);
    let ObservedRadio {
        mut radio,
        mut subscription,
    } = ObservedRadio::new(script.clone());
    let (tx, mut received) = mpsc::unbounded_channel();
    // The program ends meanwhile. A write goes on to its end all the same.
    let (_stop, mut stopped) = watch::channel(true);
    let end = dispatch_command(
        &mut radio,
        &mut subscription,
        PcOutputInterface::Usb,
        &tx,
        &mut stopped,
        RadioCommand::ApplySetting(edit),
    )
    .await;
    assert!(end.is_none(), "a setting ends no session");
    while let Ok(message) = received.try_recv() {
        let _redraw = app.update(message);
    }
    script.assert_complete().await;
    Ok(app.status_message.clone().ok_or("no message")?)
}

/// A radio that takes time for its answers. The program ends when the radio
/// gets the command `at`.
struct Ending {
    script: Script,
    at: Vec<u8>,
    stop: watch::Sender<bool>,
}

impl Transport for Ending {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        if bytes == self.at {
            let _previous = self.stop.send_replace(true);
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
async fn at_the_end_the_reading_stops_after_the_page() -> TestResult {
    let (first, second) = (WritableMcpPage::new(0)?, WritableMcpPage::new(1)?);
    let mut mock = MockTransport::new();
    mock.expect(ENTER_PROGRAMMING, ENTER_RESPONSE);
    page_answer(&mut mock, first, &[0; PAGE_SIZE]);
    page_answer(&mut mock, second, &[0; PAGE_SIZE]);
    leave_programming_mode(&mut mock);
    let script = Script::new(mock);
    let (stop, mut stopped) = watch::channel(false);
    let ObservedRadio {
        mut radio,
        mut subscription,
    } = ObservedRadio::new(Ending {
        script: script.clone(),
        at: build_read_command(second.page()).to_vec(),
        stop,
    });
    let (tx, mut received) = mpsc::unbounded_channel();

    let end = dispatch_command(
        &mut radio,
        &mut subscription,
        PcOutputInterface::Usb,
        &tx,
        &mut stopped,
        RadioCommand::ReadMemory,
    )
    .await;

    assert!(end.is_none(), "the radio takes commands");
    script.assert_complete().await;
    let mut app = App::new("script".into(), None);
    let mut notes = Vec::new();
    while let Ok(message) = received.try_recv() {
        notes.extend(app.update_unseen(message));
    }
    assert_eq!(
        notes,
        ["The memory was not read: programming mode was ended early."],
        "what the program prints after its end"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_written_setting_is_in_both_copies() -> TestResult {
    let directory = tempfile::tempdir()?;
    let copy = stored_copy(directory.path(), "SYN00001")?;
    let (mut app, edit) = change_key_beep(&copy)?;
    let page = edit.exchange().page();
    let mut mock = MockTransport::new();
    identify(&mut mock, b"FV 1.03\r");
    mock.expect(ENTER_PROGRAMMING, ENTER_RESPONSE);
    page_answer(&mut mock, page, edit.exchange().expected());
    mock.expect(
        build_write_command(page, edit.exchange().replacement()),
        &[ACK],
    );
    page_answer(&mut mock, page, edit.exchange().replacement());
    leave_programming_mode(&mut mock);
    let message = write_setting(&mut app, edit, mock).await?;
    assert_eq!(
        message,
        "Setting written and read back. The copy on this computer is new."
    );
    assert_eq!(key_beep(&app, &copy)?, (Some(true), Some(true)));
    assert!(!app.copy_may_be_old(), "the copy has the new setting");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_failed_write_keeps_the_copy_only_on_the_screen() -> TestResult {
    let directory = tempfile::tempdir()?;
    let copy = stored_copy(directory.path(), "SYN00001")?;
    for (other_bytes, begins) in [
        (true, "Nothing was written: "),
        (false, "The setting may be written: "),
    ] {
        let (mut app, edit) = change_key_beep(&copy)?;
        let page = edit.exchange().page();
        let mut mock = MockTransport::new();
        identify(&mut mock, b"FV 1.03\r");
        mock.expect(ENTER_PROGRAMMING, ENTER_RESPONSE);
        if other_bytes {
            page_answer(&mut mock, page, &[1; PAGE_SIZE]);
            leave_programming_mode(&mut mock);
        } else {
            page_answer(&mut mock, page, edit.exchange().expected());
            mock.expect_eof(build_write_command(page, edit.exchange().replacement()));
        }
        let message = write_setting(&mut app, edit, mock).await?;
        assert!(message.starts_with(begins), "{message}");
        assert!(
            message.ends_with(". Read the memory again with m, then r."),
            "{message}"
        );
        assert_eq!(key_beep(&app, &copy)?, (Some(false), None), "{message}");
        assert!(app.copy_may_be_old(), "{message}");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.status_message.as_deref(),
            Some("Key Beep: read the memory first with m, then r"),
            "another change before the memory is read again"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_refusal_before_programming_mode_keeps_both_copies() -> TestResult {
    let directory = tempfile::tempdir()?;
    let copy = stored_copy(directory.path(), "SYN00001")?;
    let (mut app, edit) = change_key_beep(&copy)?;
    let mut mock = MockTransport::new();
    identify(&mut mock, b"FV 9.99\r");
    let message = write_setting(&mut app, edit, mock).await?;
    assert!(message.starts_with("Nothing was written: "), "{message}");
    assert!(!message.contains("Read the memory again"), "{message}");
    assert_eq!(key_beep(&app, &copy)?, (Some(false), Some(false)));
    assert!(!app.copy_may_be_old(), "nothing was sent to the memory");
    Ok(())
}

#[test]
fn a_written_setting_that_the_screen_does_not_await_makes_the_copy_old() -> TestResult {
    let directory = tempfile::tempdir()?;
    let copy = stored_copy(directory.path(), "SYN00001")?;
    let (mut app, edit) = change_key_beep(&copy)?;
    let _redraw = app.update(Message::McpSettingApplied(edit.clone()));
    assert_eq!(key_beep(&app, &copy)?, (Some(true), Some(true)));
    let _redraw = app.update(Message::McpSettingApplied(edit));
    assert_eq!(key_beep(&app, &copy)?, (Some(true), None));
    assert!(app.copy_may_be_old(), "the radio has another setting");
    Ok(())
}

#[tokio::test]
async fn a_setting_written_after_the_last_picture_is_in_the_stored_copy() -> TestResult {
    let directory = tempfile::tempdir()?;
    let copy = stored_copy(directory.path(), "SYN00001")?;
    let (mut app, edit) = change_key_beep(&copy)?;
    let (mut events, _commands) = EventHandler::new();
    let late_key = KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE);
    events.sender().send(Message::Key(late_key))?;
    events.sender().send(Message::McpSettingApplied(edit))?;
    let no_screen =
        |_events: &mut EventHandler| Err::<Terminal<TestBackend>, _>(RunFailure::default());
    let signals = &mut std::future::pending;
    let ended = session::run(&mut app, &mut events, None, no_screen, signals).await;
    assert_eq!(key_beep(&app, &copy)?, (Some(true), Some(true)));
    let [note] = ended.notes.as_slice() else {
        return Err(format!("not one note: {:?}", ended.notes).into());
    };
    assert!(note.starts_with("Setting written and read back."), "{note}");
    assert_eq!(
        app.main_view,
        crate::app::MainView::SettingsMcp,
        "a key after the end still works"
    );
    Ok(())
}

/// The plan to make channel 0 in a memory without channels.
fn new_channel() -> Result<Box<ChannelPlan>, Failure> {
    let mut app = App::new("script".into(), None);
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    for number in RegularChannel::all() {
        image.channels_mut().set(&ChannelEntry::empty(number))?;
    }
    let _redraw = app.update(Message::McpReadComplete(image));
    let words = "create 0 band=vhf hz=145240000";
    let Sheet::Review {
        action: Some(Action::Channels(plan)),
        ..
    } = preview(&app, Prompt::Channels, words)?
    else {
        return Err("no plan".into());
    };
    Ok(plan)
}

/// Try to write a new channel to a radio that has other channels.
async fn write_over_other_channels() -> Result<ActionFailure, Failure> {
    let plan = new_channel()?;
    let mut mock = MockTransport::new();
    identify(&mut mock, b"FV 1.03\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.expect(ENTER_PROGRAMMING, ENTER_RESPONSE);
    for page in [0x40, 0x100, 0x20] {
        page_answer(&mut mock, WritableMcpPage::new(page)?, &[1; PAGE_SIZE]);
    }
    leave_programming_mode(&mut mock);
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    let script = Script::new(mock);
    let mut radio = Radio::new(script.clone());
    let error = plan
        .apply(&mut radio)
        .await
        .err()
        .ok_or("the channel was written")?;
    script.assert_complete().await;
    let error: Failure = RecoveryError::from(error).into();
    Ok(error.into())
}

#[tokio::test(start_paused = true)]
async fn a_failed_change_of_channels_tells_whether_the_copy_is_still_right() -> TestResult {
    let error = write_over_other_channels().await?;
    assert!(error.outdates_copy, "the radio has other channels: {error}");
    let unanswered = ChannelProgramError::Radio(Error::Timeout(Duration::from_secs(1)));
    for (error, outdates_copy) in [
        (RecoveryError::Pending, false),
        (RecoveryError::Channels(unanswered), false),
        (
            RecoveryError::Channels(ChannelProgramError::DifferentRadio),
            true,
        ),
        (RecoveryError::Stale, true),
    ] {
        let error: Failure = error.into();
        let failure = ActionFailure::from(error);
        assert_eq!(failure.outdates_copy, outdates_copy, "{failure}");
    }
    Ok(())
}

/// The library makes the journal before the radio leaves its normal mode.
#[tokio::test]
async fn a_journal_that_cannot_be_made_leaves_the_copy_right() -> TestResult {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("a file");
    std::fs::write(&file, "")?;
    let mut mock = MockTransport::new();
    identify(&mut mock, b"FV 1.03\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    let mut radio = Radio::new(mock);
    let journal = RecoveryJournal::new(file.join("journal"));
    let plan = new_channel()?;
    let failure = crate::journal::write_channels(&mut radio, &plan, &journal)
        .await
        .err()
        .ok_or("the channel was written without a journal")?;
    assert!(!failure.outdates_copy, "nothing was sent: {failure}");
    assert!(
        failure.to_string().ends_with(". Nothing was written."),
        "{failure}"
    );
    Ok(())
}
