//! A connection that breaks in programming mode, while other ports of the radio
//! are connected. The call ends that mode at one of them.

use std::panic::resume_unwind;
use std::sync::atomic::AtomicBool;

use super::bluetooth::{BOTH, paired};
use super::*;
use crate::protocol::mcp::regions;
use crate::radio::programming::SESSION_IDLE_LIMIT;
use crate::radio::session::{Access, Request, Writes};
use crate::tm_d750::session::Planned;

/// The ports that were opened and closed, and what began and ended programming
/// mode. The exit is a line at another port than that of the session.
fn session_of(radio: &TmD750<Computer>) -> Vec<String> {
    let mut lines = heard(radio);
    lines.retain(|line| line.starts_with(['+', '-', '0', 'E']));
    lines
}

/// Let the connection break when the last page is read.
fn break_while_reading(radio: &TmD750<Computer>) -> TestResult {
    let page = Settings::pages().last().ok_or("no pages")?;
    set_fault(radio, Fault::BreakOnRead(page.address().as_u32(), 1));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn programming_mode_ends_at_another_port() -> TestResult {
    for (mut radio, session) in [
        (
            found(both()?)?,
            vec![
                "+ main unit",
                "+ panel",
                "0M PROGRAM",
                "E\r",
                "- main unit",
                "- panel",
            ],
        ),
        (
            TmD750::at_with(both()?, PANEL)?,
            vec![
                "+ panel",
                "+ main unit",
                "0M PROGRAM",
                "E\r",
                "- panel",
                "- main unit",
            ],
        ),
        (
            paired(BOTH)?,
            vec![
                "+ bluetooth",
                "+ main unit",
                "+ panel",
                "0M PROGRAM",
                "E\r",
                "- bluetooth",
                "- main unit",
                "- panel",
            ],
        ),
    ] {
        let steps_seen = watch(&mut radio);
        break_while_reading(&radio)?;
        let error = failed(radio.read_settings().await)?;
        assert_eq!(session_of(&radio), session);
        assert_eq!(
            error.to_string(),
            "the connection to the radio broke while its memory was read; nothing was changed; \
             check the connection, and try again"
        );
        assert!(!error.needs_power_cycle(), "{error}");
        assert!(
            !taken(&steps_seen).contains(&SessionStep::Restarting),
            "it returns at once: {session:?}"
        );

        // The next call waits until the radio has started again.
        radio.host().machine().fault = None;
        let settings = radio.read_settings().await?;
        assert_eq!(settings.get(Setting::BeepVolume), "Level 5", "{session:?}");
    }
    Ok(())
}

/// How long a program goes on after the end of the session.
const AFTER_THE_END: Duration = Duration::from_millis(300);

/// Do what takes a program longer than the radio waits, until the radio has got
/// the end of the session, and for [`AFTER_THE_END`] more.
fn work_past_the_end(computer: &Computer, is_done: &AtomicBool) {
    let begun = std::time::Instant::now();
    let has_ended = || computer.machine().heard.iter().any(|line| line == "E\r");
    while !has_ended() && begun.elapsed() < 2 * SESSION_IDLE_LIMIT {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(AFTER_THE_END);
    is_done.store(true, Ordering::Relaxed);
}

/// A radio whose connection breaks while it waits for the program, and a
/// request that is long enough to look for WLAN. It is off, so the session
/// waits for the display, too.
fn breaks_while_it_waits() -> Result<(TmD750<Computer>, Request), Box<dyn std::error::Error>> {
    let radio = TmD750::at_with(both()?, PANEL)?;
    let kept_alive_with = regions::SMALLEST_PAGE.address().as_u32();
    set_fault(&radio, Fault::BreakOnRead(kept_alive_with, 1));
    let pages = Settings::pages().iter().rev().take(20).rev();
    Ok((radio, Request::new(Access::Read, pages.copied().collect())))
}

/// The cable is pulled while the program works out what to write, or while its
/// display stands still. The call waits for that, and the radio does not.
#[tokio::test]
async fn the_end_does_not_wait_for_the_work_of_the_program() -> TestResult {
    for is_display in [false, true] {
        let (mut radio, request) = breaks_while_it_waits()?;
        // Its clock has run for a while.
        radio.host().machine().pass(Duration::from_secs(60));
        let is_done = Arc::new(AtomicBool::new(false));
        let (computer, done) = (radio.host().clone(), Arc::clone(&is_done));
        radio.on_progress(move |step| {
            if is_display && matches!(step, SessionStep::Reading(_)) {
                work_past_the_end(&computer, &done);
            }
        });
        let (computer, done) = (radio.host().clone(), Arc::clone(&is_done));
        let plan = move |_identity: Identity, _pages: Vec<(Page, Vec<u8>)>| {
            if !is_display {
                work_past_the_end(&computer, &done);
            }
            Ok((Writes::default(), Planned::reading(())))
        };
        let error = failed(radio.session(request, plan).await)?;
        assert!(matches!(error.failure(), Failure::CutOff), "{error}");
        assert!(!error.needs_power_cycle(), "{is_display}: {error}");
        assert!(session_of(&radio).contains(&"E\r".to_owned()));
        assert!(is_done.load(Ordering::Relaxed), "{is_display}: it goes on");
        let Condition::Restarts(since) = radio.condition else {
            return Err(format!("{is_display}: it starts again").into());
        };
        // So the next call does not wait for longer than the radio takes.
        let ago = radio.host().now().saturating_sub(since);
        assert!(ago > AFTER_THE_END / 2, "{is_display}: {ago:?}");
    }
    Ok(())
}

/// The display stands still when the cable is pulled, and fails after that.
#[tokio::test]
async fn a_display_that_panics_after_the_break_does_not_go_unnoticed() -> TestResult {
    let (mut radio, request) = breaks_while_it_waits()?;
    let computer = radio.host().clone();
    radio.on_progress(move |step| {
        if matches!(step, SessionStep::Reading(_)) {
            work_past_the_end(&computer, &AtomicBool::new(false));
            resume_unwind(Box::new("a bug"));
        }
    });
    let computer = radio.host().clone();
    let call = tokio::spawn(async move {
        let plan = |_identity: Identity, _pages: Vec<(Page, Vec<u8>)>| {
            Ok((Writes::default(), Planned::reading(())))
        };
        radio.session(request, plan).await.map(|_nothing| ())
    });
    let failure = call.await.err().ok_or("the call has to panic")?;
    let panic = failure.into_panic();
    assert_eq!(panic.downcast_ref(), Some(&"a bug"), "with the same value");
    assert!(computer.machine().heard.contains(&"E\r".to_owned()));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_break_while_writing_is_put_right_at_once() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let steps_seen = watch(&mut radio);
    set_fault(&radio, Fault::BreakAfterWrites(1));
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert!(
        !taken(&steps_seen).contains(&SessionStep::Restarting),
        "it returns at once"
    );
    assert_eq!(error.written(), Written::Partly);
    assert_eq!(
        error.to_string(),
        format!(
            "the connection to the radio broke before it confirmed the last change; \
             some of the changes were made; {} holds its old or its new value; \
             the backup is {}; \
             check the connection, then read the settings or restore the backup",
            Setting::AprsStatusText1,
            backup.display()
        )
    );
    assert!(memory(&radio) != original, "the first page was written");
    let _report = radio
        .change_settings(folder.file("between.d750"), error.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// All of the work was done by then.
#[tokio::test(start_paused = true)]
async fn a_break_at_the_end_does_not_fail_the_call() -> TestResult {
    let folder = Folder::new()?;
    for (fault, stays_away) in [
        (Fault::BreakOnExit, false),
        (Fault::BreakOnExit, true),
        (Fault::ExitLost, false),
    ] {
        let mut radio = found(both()?)?;
        set_fault(&radio, fault);
        let computer = radio.host().clone();
        radio.on_progress(move |step| {
            if stays_away && step == SessionStep::Restarting {
                computer.machine().fault = Some(Fault::PortStaysAway);
            }
        });
        let backup = folder.file(&format!("{fault:?}-{stays_away}.d750"));
        let changed = radio.change_settings(&backup, two_pages()?).await;
        assert!(session_of(&radio).contains(&"E\r".to_owned()), "{fault:?}");
        if !stays_away {
            assert_eq!(changed?.changed().len(), 2);
            assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
            continue;
        }
        let error = failed(changed)?;
        assert_eq!(
            error.to_string(),
            format!(
                "the port of the radio has not come back after its restart; \
                 the changes were made; the backup is {}; \
                 check the cable, or turn the radio off and on",
                backup.display()
            )
        );
    }
    Ok(())
}

/// Nobody waits for the end of a call that was dropped.
#[tokio::test(start_paused = true)]
async fn a_call_that_was_dropped_or_stopped_ends_there_too() -> TestResult {
    let third_page = SessionStep::Reading(Progress {
        done: 3,
        total: Settings::pages().len(),
    });
    for is_dropped in [true, false] {
        let mut radio = TmD750::at_with(both()?, PANEL)?;
        set_fault(&radio, Fault::BreakOnExit);
        let reached = at_step(&mut radio, third_page);
        let stop = radio.stop_handle();
        if is_dropped {
            tokio::select! {
                biased;
                message = reached => message?,
                result = radio.read_settings() => {
                    return Err(format!("it ended before {third_page}: {result:?}").into());
                }
            }
        } else {
            let stopped = async { reached.await.map(|()| stop.stop()) };
            let (read, stopped) = tokio::join!(radio.read_settings(), stopped);
            stopped?;
            let error = failed(read)?;
            assert!(matches!(error.failure(), Failure::Stopped), "{error}");
            assert!(!error.needs_power_cycle(), "{error}");
        }
        let gain = radio.read_setting(Setting::VoxGain).await?;
        assert_eq!(gain, "4", "dropped: {is_dropped}");
        assert!(session_of(&radio).contains(&"E\r".to_owned()));
    }
    Ok(())
}

/// The radio can take commands then. In D-STAR data mode it would transmit
/// what comes.
#[tokio::test(start_paused = true)]
async fn nothing_is_sent_when_programming_mode_was_not_confirmed() -> TestResult {
    let mut radio = found(both()?)?;
    set_fault(&radio, Fault::BreakOnEntry);
    let error = failed(radio.read_settings().await)?;
    assert!(error.needs_power_cycle(), "{error}");
    assert_eq!(
        session_of(&radio),
        [
            "+ main unit",
            "+ panel",
            "0M PROGRAM",
            "- main unit",
            "- panel",
        ]
    );
    Ok(())
}

/// The radio itself has stopped answering then.
#[tokio::test(start_paused = true)]
async fn nothing_is_sent_elsewhere_while_the_connection_stands() -> TestResult {
    let mut radio = found(both()?)?;
    set_fault(&radio, Fault::ExitUnanswered);
    let error = failed(radio.read_settings().await)?;
    assert!(error.needs_power_cycle(), "{error}");
    let session = session_of(&radio);
    assert!(session.contains(&"E".to_owned()), "{session:?}");
    assert!(!session.contains(&"E\r".to_owned()), "{session:?}");
    Ok(())
}

/// Somebody has turned the radio off, so its other port has gone, too.
#[tokio::test(start_paused = true)]
async fn a_radio_that_loses_all_ports_may_be_stuck() -> TestResult {
    let mut radio = TmD750::at_with(both()?, PANEL)?;
    let computer = radio.host().clone();
    let mut is_off = false;
    radio.on_progress(move |step| {
        if matches!(step, SessionStep::Reading(_)) && !is_off {
            is_off = true;
            computer.machine().restart();
        }
    });
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "the connection to the radio broke while its memory was read; nothing was changed; \
         turn the radio off and on, and try again"
    );
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// Nothing tells before that the port of the panel is one of another radio.
#[tokio::test(start_paused = true)]
async fn another_radio_at_the_other_port_goes_on() -> TestResult {
    let mut other = Computer::with(&factory()?);
    other.ports = vec![port(PANEL, true)];
    let mut computer = Computer::with(&factory()?);
    computer.others.push(other.clone());
    let mut radio = found(computer)?;
    break_while_reading(&radio)?;
    let error = failed(radio.read_settings().await)?;
    assert!(error.needs_power_cycle(), "{error}");
    let heard = other.machine().heard.clone();
    assert_eq!(heard.first().map(String::as_str), Some("+ panel"));
    assert_eq!(heard.get(1).map(String::as_str), Some("E"));
    assert_eq!(heard.last().map(String::as_str), Some("- panel"));
    let mut other = found(other)?;
    assert_eq!(other.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}
