//! Calls that end early, and what the next one does.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;

use tokio::sync::oneshot;

use super::*;
use crate::radio::readiness::SETTLE_QUIET;
use crate::tm_d750::simulator::MAIN_UNIT_IS_BACK;

/// The step after `done` pages of a complete backup.
fn reading(done: usize) -> SessionStep {
    SessionStep::Reading(Progress {
        done,
        total: EVERYTHING,
    })
}

/// The step after `done` of two pages.
fn writing(done: usize) -> SessionStep {
    SessionStep::Writing(Progress { done, total: 2 })
}

/// Send a message when a call comes to `step`.
fn at_step(radio: &mut TmD750<Computer>, step: SessionStep) -> oneshot::Receiver<()> {
    let (reached, message) = oneshot::channel();
    let mut reached = Some(reached);
    radio.on_progress(move |now| {
        if now == step
            && let Some(reached) = reached.take()
        {
            let _sent = reached.send(());
        }
    });
    message
}

/// Begin to change two settings, and drop the call when it comes to `step`.
async fn drop_a_change(
    radio: &mut TmD750<Computer>,
    backup: &Path,
    step: SessionStep,
) -> TestResult {
    let changes = two_pages()?;
    let reached = at_step(radio, step);
    tokio::select! {
        biased;
        message = reached => Ok(message?),
        result = radio.change_settings(backup, changes) => {
            Err(format!("it ended before {step}: {result:?}").into())
        }
    }
}

/// Where in the list of what the radio heard `line` stands for the first time.
fn place_of(heard: &[String], line: &str) -> Result<usize, String> {
    let place = heard.iter().position(|heard| heard == line);
    place.ok_or_else(|| format!("no {line}"))
}

#[tokio::test(start_paused = true)]
async fn a_dropped_call_leaves_programming_mode_and_writes_nothing() -> TestResult {
    let folder = Folder::new()?;
    for (number, step, saved) in [
        (0, reading(3), false),
        (1, reading(EVERYTHING), false),
        (2, SessionStep::SavingBackup, true),
    ] {
        let mut radio = fresh()?;
        let original = memory(&radio);
        let backup = folder.file(&format!("{number}.d750"));
        drop_a_change(&mut radio, &backup, step).await?;
        assert!(
            radio.host().machine().is_programmed(),
            "{step}: it is dropped in the middle of a session"
        );

        // The next call waits for the end of the session and for the radio.
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4", "{step}");
        assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK, "{step}");
        assert!(memory(&radio) == original, "{step}");
        assert_eq!(backup.exists(), saved, "{step}");
        assert_eq!(opens_and_closes(&radio), (3, 3), "{step}");
        let heard = heard(&radio);
        let end = place_of(&heard, "E")?;
        assert_eq!(heard.get(end + 1).map(String::as_str), Some("- main unit"));
        let reads = heard.iter().filter(|line| line.starts_with('R')).count();
        if step == reading(3) {
            assert!(reads < 6, "it stopped soon: {reads}");
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_dropped_call_that_writes_finishes() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    drop_a_change(&mut radio, &backup, writing(1)).await?;
    let now = radio.read_settings().await?;
    assert_eq!(now.get(Setting::BeepVolume), "Level 3");
    assert_eq!(now.get(Setting::AprsStatusText1), "Hello");
    assert_eq!(radio.host().machine().writes(), 2, "both pages, once");
    assert!(backup.exists(), "the way back");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_dropped_in_the_last_wait_is_waited_for() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    drop_a_change(&mut radio, &backup, SessionStep::Restarting).await?;
    assert!(!radio.host().machine().is_programmed(), "it had ended");
    let settings = radio.read_settings().await?;
    assert_eq!(settings.get(Setting::BeepVolume), "Level 3");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_a_dropped_call_has_restarted_can_be_waited_for() -> TestResult {
    let folder = Folder::new()?;
    for (number, timeout) in [Duration::from_secs(60), Duration::ZERO]
        .into_iter()
        .enumerate()
    {
        let mut radio = fresh()?;
        let backup = folder.file(&format!("{number}.d750"));
        drop_a_change(&mut radio, &backup, SessionStep::Restarting).await?;
        let waited = radio.wait_until_ready(timeout).await;
        assert_eq!(waited.is_ok(), !timeout.is_zero(), "{waited:?}");

        // Without a wait of its own, the next call waits as before.
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
        assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK, "{timeout:?}");
    }
    Ok(())
}

/// The task of a dropped call ends with its runtime, in the middle of a
/// session.
#[test]
fn a_session_that_ends_with_its_runtime_leaves_the_radio_stuck() -> TestResult {
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
    };
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    runtime()?.block_on(drop_a_change(&mut radio, &backup, reading(3)))?;
    let error = failed(runtime()?.block_on(radio.read_settings()))?;
    assert!(
        matches!(error.failure(), Failure::InProgrammingMode),
        "{error}"
    );
    assert!(error.needs_power_cycle(), "{error}");
    radio.host().machine().restart();
    let _settings = runtime()?.block_on(radio.read_settings())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_in_programming_mode_answers_after_it_was_turned_off_and_on() -> TestResult {
    let mut radio = fresh()?;
    let address = Settings::pages().last().ok_or("pages")?.address().as_u32();
    set_fault(&radio, Fault::BreakOnRead(address, 1));
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "the connection to the radio broke while its memory was read; nothing was changed; \
         turn the radio off and on, and try again"
    );
    assert!(error.needs_power_cycle(), "{error}");

    // Nobody has turned it off and on.
    radio.host().machine().fault = None;
    let before = radio.host().now();
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(
        error.to_string(),
        "the radio does not answer: an earlier call was cut off while it read or wrote the \
         memory; nothing was changed; turn the radio off and on, and try again"
    );
    assert!(error.needs_power_cycle(), "{error}");
    let waited = radio.host().now().saturating_sub(before);
    assert!(
        (15..=30).contains(&waited.as_secs()),
        "it waits for the user: {waited:?}"
    );

    radio.host().machine().restart();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let _settings = radio.read_settings().await?;
    Ok(())
}

/// The cable is out, or the radio is off, when the next call comes.
#[tokio::test(start_paused = true)]
async fn a_port_that_is_gone_after_a_session_went_wrong_is_named() -> TestResult {
    let mut radio = fresh()?;
    let address = Settings::pages().last().ok_or("pages")?.address().as_u32();
    set_fault(&radio, Fault::BreakOnRead(address, 1));
    let _error = failed(radio.read_settings().await)?;
    set_fault(&radio, Fault::PortStaysAway);
    radio.host().machine().restart();
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(
        error.to_string(),
        "/dev/cu.usbmodem101 is not there; nothing was changed; \
         check the cable, and that the radio is on"
    );

    // The call after that waits again.
    radio.host().machine().fault = None;
    radio.host().machine().restart();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// The end of programming mode was not confirmed, and the radio starts all the
/// same.
#[tokio::test(start_paused = true)]
async fn a_radio_that_is_not_stuck_is_found_out() -> TestResult {
    let mut radio = fresh()?;
    set_fault(&radio, Fault::ExitUnconfirmed);
    let settings = radio.read_settings().await?;
    assert_eq!(settings.get(Setting::BeepVolume), "Level 5");
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK, "it waited");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_waits_for_a_radio_that_its_user_restarted() -> TestResult {
    let mut radio = fresh()?;
    let connection = radio.connect().await?;
    radio.host().machine().restart();
    drop(connection);
    let steps_seen = watch(&mut radio);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK);
    assert_eq!(taken(&steps_seen), [SessionStep::Restarting]);

    // It answers at once now, and nobody has a connection.
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK);
    radio.host().machine().restart();
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(
        error.to_string(),
        "/dev/cu.usbmodem101 is not there; nothing was changed; \
         check the cable, and that the radio is on"
    );
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK, "it fails at once");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_stays_away_after_a_connection_is_not_waited_for_twice() -> TestResult {
    let mut radio = fresh()?;
    drop(radio.connect().await?);
    set_fault(&radio, Fault::PortStaysAway);
    radio.host().machine().restart();
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::PortMissing { .. }),
        "{error}"
    );
    let waited = radio.host().now();
    assert!(
        (55..=65).contains(&waited.as_secs()),
        "up to a minute: {waited:?}"
    );
    let _error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(radio.host().now(), waited);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_next_call_waits_for_a_radio_that_did_not_come_back_in_time() -> TestResult {
    let mut radio = fresh()?;
    set_fault(&radio, Fault::PortStaysAway);
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "the port of the radio has not come back after its restart; nothing was changed; \
         check the cable, or turn the radio off and on"
    );
    radio.host().machine().fault = None;
    radio.host().machine().restart();
    let _settings = radio.read_settings().await?;
    Ok(())
}

#[tokio::test]
async fn a_call_stops_before_it_writes() -> TestResult {
    let folder = Folder::new()?;
    for (number, at, saved) in [
        (0, reading(1), false),
        (1, reading(EVERYTHING), false),
        (2, SessionStep::SavingBackup, true),
    ] {
        let backup = folder.file(&format!("{number}.d750"));
        let mut radio = fresh()?;
        let stop = radio.stop_handle();
        radio.on_progress(move |step| {
            if step == at {
                stop.stop();
            }
        });
        let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
        assert!(matches!(error.failure(), Failure::Stopped), "{error}");
        assert!(
            error
                .to_string()
                .starts_with("stopped; nothing was changed"),
            "{error}"
        );
        assert!(!error.needs_power_cycle(), "the session ended in order");
        assert_eq!(backup.exists(), saved, "{at}");
        assert_eq!(error.backup_file().is_some(), saved, "{at}");
        assert_eq!(radio.host().machine().writes(), 0, "{at}");
        assert_eq!(radio.host().now(), Duration::ZERO, "{at}: it waits no more");
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4", "{at}");
    }
    Ok(())
}

#[tokio::test]
async fn a_call_that_writes_finishes() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == writing(1) {
            stop.stop();
        }
    });
    let report = radio
        .change_settings(folder.file("before.d750"), two_pages()?)
        .await?;
    assert_eq!(report.changed().len(), 2);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "the next call");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// The work of a call is done when it waits for the radio, so it has a result.
#[tokio::test]
async fn a_stop_in_the_last_wait_keeps_the_result() -> TestResult {
    let mut radio = fresh()?;
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            stop.stop();
        }
    });
    let settings = radio.read_settings().await?;
    assert_eq!(settings.get(Setting::BeepVolume), "Level 5");
    assert_eq!(radio.host().now(), Duration::ZERO, "it does not wait");
    radio.on_progress(|_step| {});
    let error = failed(radio.read_settings().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "the next call");
    let _settings = radio.read_settings().await?;
    Ok(())
}

#[tokio::test]
async fn a_signal_stops_one_call() -> TestResult {
    let mut radio = fresh()?;
    let signal = at_step(
        &mut radio,
        SessionStep::Reading(Progress {
            done: 3,
            total: Settings::pages().len(),
        }),
    );
    radio.stop_when(signal);
    let error = failed(radio.read_settings().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    let reads = heard(&radio);
    let reads = reads.iter().filter(|line| line.starts_with('R')).count();
    assert!(reads < 6, "it stopped soon: {reads}");
    assert!(!radio.host().machine().is_programmed(), "in order");
    let _settings = radio.read_settings().await?;
    Ok(())
}

/// A program works until Ctrl-C, and calls the radio again then.
#[tokio::test(start_paused = true)]
async fn a_signal_between_two_calls_is_taken_by_the_program() -> TestResult {
    let mut radio = fresh()?;
    let stop = radio.stop_handle();
    let long = Duration::from_secs(60);
    let waited = tokio::time::timeout(long, stop.stopped()).await;
    assert!(waited.is_err(), "nobody stopped it");

    radio.stop_when(tokio::time::sleep(Duration::from_secs(5)));
    tokio::time::timeout(long, stop.stopped()).await?;
    let _settings = radio.read_settings().await?;

    // One that came before the wait.
    stop.stop();
    tokio::time::timeout(long, stop.stopped()).await?;
    let _settings = radio.read_settings().await?;
    Ok(())
}

/// The wait for the panel's port ends too.
#[tokio::test(start_paused = true)]
async fn a_call_stops_before_it_opens_the_port() -> TestResult {
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port("/dev/cu.usbmodem0x001", true)];
    let mut radio = found(computer)?;
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Settling {
            stop.stop();
        }
    });
    let error = failed(radio.read_settings().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    assert_eq!(opens_and_closes(&radio), (0, 0));
    assert!(radio.host().now() < SETTLE_QUIET, "it did not wait");
    Ok(())
}

#[test]
fn a_display_that_panics_leaves_the_radio_in_order() -> TestResult {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let folder = Folder::new()?;
    for (number, at) in [(0, reading(3)), (1, SessionStep::SavingBackup)] {
        let mut radio = fresh()?;
        radio.on_progress(move |step| {
            if step == at {
                resume_unwind(Box::new("a bug"));
            }
        });
        let backup = folder.file(&format!("{number}.d750"));
        let changes = two_pages()?;
        let call = AssertUnwindSafe(|| runtime.block_on(radio.change_settings(backup, changes)));
        let panic = catch_unwind(call).err().ok_or("the call has to panic")?;
        assert_eq!(panic.downcast_ref(), Some(&"a bug"), "with the same value");
        assert_eq!(opens_and_closes(&radio), (1, 1), "{at}");
        assert!(!radio.host().machine().is_programmed(), "{at}");
        assert_eq!(radio.host().machine().writes(), 0, "{at}");
        let gain = runtime.block_on(radio.read_setting(Setting::VoxGain))?;
        assert_eq!(gain, "4", "{at}");
    }
    Ok(())
}
