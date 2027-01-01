//! Settings, read and changed with commands and in programming mode.

use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

use tokio::runtime::Handle;
use tokio::task::yield_now;
use tokio::time::Instant;

use super::*;
use crate::protocol::mcp::regions;
use crate::radio::programming::{CLOCK_SETUP_TIME, SESSION_IDLE_LIMIT};
use crate::radio::session::{Access, Request, Writes};
use crate::settings::fixture::with_one_band;
use crate::tm_d750::session::Planned;
use crate::tm_d750::simulator::MAIN_UNIT_IS_BACK;

#[tokio::test]
async fn changes_are_saved_written_and_undone() -> TestResult {
    let folder = Folder::new()?;
    let before = factory()?;
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let original = memory(&radio);
    let backup = folder.file("before.d750");
    let report = radio
        .change_settings(
            &backup,
            [
                Setting::BeepVolume.to("Level 3")?,
                Setting::AprsMyCallsign.to("N0CALL-9")?,
                Setting::BeepVolume.to("Level 1")?.in_profile(Profile::Pm1),
                Setting::VoxGain.to(4)?,
            ],
        )
        .await?;
    assert_eq!(
        report.to_string(),
        format!(
            "Menu 921 Beep Volume: Level 5 -> Level 3\n\
             Menu 500 APRS My Callsign: \"NOCALL\" -> \"N0CALL-9\"\n\
             Menu 921 Beep Volume in PM1: Level 5 -> Level 1\n\
             The settings from before are in {}.",
            backup.display()
        ),
        "the setting that keeps its value is left out"
    );
    assert_eq!(taken(&steps_seen), steps(EVERYTHING, true, 3));
    assert_eq!(radio.host().machine().writes(), 3, "one write a page");

    let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
    assert_eq!(saved.differences(&before), []);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&backup)?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "only its owner can read the backup");
    }
    let now = radio.read_settings().await?;
    assert_eq!(taken(&steps_seen), steps(Settings::pages().len(), false, 0));
    assert_eq!(now.get(Setting::BeepVolume), "Level 3");
    assert_eq!(now.get(Setting::AprsMyCallsign), "N0CALL-9");
    assert_eq!(now.get_in(Setting::BeepVolume, Profile::Pm1), "Level 1");
    assert_eq!(now.get_in(Setting::BeepVolume, Profile::Pm2), "Level 5");

    let undone = radio
        .change_settings(folder.file("between.d750"), report.undo())
        .await?;
    assert_eq!(undone.changed().len(), 3);
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// Longer than the radio waits in programming mode.
fn work_long() {
    std::thread::sleep(SESSION_IDLE_LIMIT + SESSION_IDLE_LIMIT / 3);
}

/// How many pages the radio was asked for only to keep it in programming mode.
fn kept_alive(radio: &TmD750<Computer>) -> usize {
    let address = regions::SMALLEST_PAGE.address().as_u32();
    let read = format!("R {address:06X}");
    heard(radio).iter().filter(|line| **line == read).count() - 1
}

#[tokio::test]
async fn slow_planning_does_not_end_the_session() -> TestResult {
    let plan = |_identity: Identity, pages: Vec<(Page, Vec<u8>)>| {
        work_long();
        Ok((Writes::default(), Planned::reading(pages.len())))
    };
    let request = || Request::new(Access::Read, vec![regions::SMALLEST_PAGE]);
    let mut radio = fresh()?;
    assert_eq!(radio.session(request(), plan).await?, (1, None));
    assert!(kept_alive(&radio) > 1, "again and again");

    let mut breaks = fresh()?;
    let address = regions::SMALLEST_PAGE.address().as_u32();
    set_fault(&breaks, Fault::BreakOnRead(address, 2));
    let error = failed(breaks.session(request(), plan).await)?;
    assert!(matches!(error.failure(), Failure::CutOff), "{error}");
    Ok(())
}

/// Somebody has stopped the output of a terminal, for example.
#[tokio::test]
async fn a_slow_display_does_not_end_the_session() -> TestResult {
    let folder = Folder::new()?;
    for (number, slow) in [
        SessionStep::Reading(Progress {
            done: 3,
            total: EVERYTHING,
        }),
        SessionStep::SavingBackup,
        SessionStep::Writing(Progress { done: 1, total: 2 }),
        SessionStep::Writing(Progress { done: 2, total: 2 }),
    ]
    .into_iter()
    .enumerate()
    {
        let mut radio = fresh()?;
        radio.on_progress(move |step| {
            if step == slow {
                work_long();
            }
        });
        let report = radio
            .change_settings(folder.file(&format!("{number}.d750")), two_pages()?)
            .await
            .map_err(|error| format!("{slow}: {error}"))?;
        assert_eq!(report.changed().len(), 2, "{slow}: {report:?}");
        assert!(kept_alive(&radio) > 1, "{slow}: again and again");
    }
    Ok(())
}

/// Do `work` on a runtime whose only thread for files is busy for long when the
/// backup is to be saved. Its clock stands still until then, so that a slow
/// computer changes nothing before.
fn with_a_slow_disk<R>(
    radio: &mut TmD750<Computer>,
    work: impl AsyncFnOnce(&mut TmD750<Computer>) -> R,
) -> io::Result<R> {
    radio.on_progress(|step| {
        if step == SessionStep::SavingBackup {
            tokio::time::resume();
            drop(tokio::task::spawn_blocking(work_long));
        }
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .max_blocking_threads(1)
        .build()?;
    Ok(runtime.block_on(work(radio)))
}

#[test]
fn a_slow_disk_does_not_end_the_session() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let changes = two_pages()?;
    let report = with_a_slow_disk(&mut radio, async |radio| {
        radio
            .change_settings(folder.file("before.d750"), changes)
            .await
    })??;
    assert_eq!(report.changed().len(), 2, "both were made: {report:?}");
    assert!(kept_alive(&radio) > 1, "again and again");
    Ok(())
}

#[test]
fn a_session_that_breaks_while_the_backup_is_saved_is_an_error() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("copy.d750");
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port(PANEL, true)];
    let mut radio = found(computer)?;
    let address = regions::SMALLEST_PAGE.address().as_u32();
    set_fault(&radio, Fault::BreakOnRead(address, 2));
    let error = failed(with_a_slow_disk(&mut radio, async |radio| {
        radio.back_up(&backup).await
    })?)?;
    assert!(matches!(error.failure(), Failure::CutOff), "{error}");
    let session = error.session().ok_or("it had begun a session")?;
    assert!(
        matches!(session.error, Some(Error::Transport(_))),
        "{session:?}"
    );
    assert!(error.needs_power_cycle(), "the radio waits for a page");
    assert_eq!(error.backup_file(), Some(backup.as_path()));
    let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
    assert_eq!(saved.differences(&factory()?), [], "the file is complete");
    Ok(())
}

#[tokio::test]
async fn commands_leave_the_radio_in_operation() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let original = memory(&radio);
    let changes = [Setting::VoxGain.to(7)?, Setting::VoxDelay.to("1000 ms")?];
    let report = radio
        .change_settings(folder.file("before.d750"), changes)
        .await?;
    assert_eq!(
        report.to_string(),
        "Menu 151 VOX Gain: 4 -> 7\nMenu 152 VOX Delay: 500 ms -> 1000 ms"
    );
    assert_eq!(report.backup_file(), None);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "7");
    assert!(!was_programmed(&radio), "commands did it all");
    let _undone = radio
        .change_settings(folder.file("before.d750"), report.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    assert_eq!(folder.files()?, 0);
    Ok(())
}

/// After a start with NTP Auto Correction on, the panel stores that and the
/// time zone once more, as they were then.
#[tokio::test(start_paused = true)]
async fn the_panel_takes_no_clock_setting_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let turned_on = [
        Setting::NtpAutoCorrection.to("On")?,
        Setting::TimeZone.to("UTC+09:15")?,
    ];
    let _started = radio
        .change_settings(folder.file("0.d750"), turned_on)
        .await?;
    // Each has whether the panel can still store something when it comes.
    let other_zone = Setting::TimeZone.to("UTC-10:00")?;
    let off = Setting::NtpAutoCorrection.to("Off")?;
    let louder = Setting::BeepVolume.to("Level 7")?;
    let in_pm1 = Setting::TimeZone.to("UTC-10:00")?.in_profile(Profile::Pm1);
    let last_zone = Setting::TimeZone.to("UTC+01:00")?;
    for (number, (change, has_to_wait)) in [
        (louder, false),
        (in_pm1, false),
        (other_zone, true),
        (off, true),
        (last_zone, false),
    ]
    .into_iter()
    .enumerate()
    {
        let _before = taken(&steps_seen);
        let file = folder.file(&format!("{}.d750", number + 1));
        let report = radio.change_settings(file, [change.clone()]).await?;
        let waited = taken(&steps_seen).contains(&SessionStep::AwaitingClock);
        assert_eq!(waited, has_to_wait, "{report}");
        let profile = change.profile().unwrap_or(Profile::PmOff);
        let now = radio.read_settings().await?;
        assert_eq!(
            now.get_in(change.setting(), profile),
            *change.value(),
            "{report}"
        );
    }
    Ok(())
}

/// The panel stores them in the profile that is in use then. A program with a
/// session of its own loses nothing either, whatever the order of its pages.
#[tokio::test(start_paused = true)]
async fn a_session_waits_for_the_panel_when_it_could_undo_a_change() -> TestResult {
    let on = Setting::NtpAutoCorrection.to("On")?;
    let off = Setting::NtpAutoCorrection.to("Off")?;
    let zone = Setting::TimeZone.to("UTC+09:15")?;
    let recall = Setting::ActiveProfile.to("PM1")?;
    let louder = Setting::BeepVolume.to("Level 7")?;
    let in_pm1 = |change: &Change| change.clone().in_profile(Profile::Pm1);
    let in_both = vec![on.clone(), in_pm1(&on)];
    // Each has whether it waits with its pages in order, and with them reversed.
    for (started_with, changes, waits) in [
        (vec![], vec![zone.clone()], [false; 2]),
        (vec![], vec![on.clone()], [false; 2]),
        (vec![in_pm1(&on)], vec![on.clone()], [false; 2]),
        (vec![on.clone()], vec![louder], [false; 2]),
        (vec![on.clone()], vec![in_pm1(&zone)], [false; 2]),
        (vec![on.clone()], vec![zone.clone()], [true; 2]),
        (vec![on.clone()], vec![off.clone()], [true; 2]),
        (vec![on], vec![recall.clone()], [true; 2]),
        (in_both.clone(), vec![recall.clone()], [false; 2]),
        (
            in_both.clone(),
            vec![recall.clone(), in_pm1(&zone)],
            [true; 2],
        ),
        // Reversed, PM Off gets its new value while it is still in use.
        (in_both, vec![recall, off], [false, true]),
    ] {
        for (is_reversed, has_to_wait) in [false, true].into_iter().zip(waits) {
            let row = format!("{started_with:?}, then {changes:?}, reversed: {is_reversed}");
            let before = Settings::new(stored(factory()?.configuration(), &started_with)?)?;
            let after = stored(before.configuration(), &changes)?;
            let mut pages = before.configuration().replacements(&after)?;
            if is_reversed {
                pages.reverse();
            }
            let mut computer = Computer::with(&before);
            computer.machine().restart();
            computer.wait(MAIN_UNIT_IS_BACK).await;
            let port = Endpoint::from(port(MAIN_UNIT, false));
            let mut radio = Radio::new(computer.open(&port, DEFAULT_BAUD).await?);
            let mut session = radio.enter_mcp().await?;
            let begun = Instant::now();
            let _report = session
                .compare_exchange_pages(&pages, |_page| async { Ok(()) }, |_progress| async {})
                .await?;
            assert_eq!(begun.elapsed() >= CLOCK_SETUP_TIME, has_to_wait, "{row}");
            session.exit().await?;
            let held = computer.machine().memory.clone();
            for (page, bytes) in after.pages() {
                let start = page.address().as_usize();
                let now = held.get(start..start + page.len());
                assert_eq!(now, Some(bytes), "{row}: {page:?}");
            }
        }
    }
    Ok(())
}

/// The radio stops answering when it is to transmit on a band that the display
/// hides. A command and programming mode refuse that alike.
#[tokio::test]
async fn a_hidden_band_does_not_become_the_ptt_band() -> TestResult {
    let folder = Folder::new()?;
    for changed in [Setting::ControlBand, Setting::PttBand] {
        for is_programmed in [false, true] {
            let what = format!("{changed}, in programming mode {is_programmed}");
            let mut radio = found(Computer::with(&with_one_band(&factory()?)?))?;
            let original = memory(&radio);
            let mut changes = vec![changed.to("B Band")?];
            if is_programmed {
                // It has no command.
                changes.push(Setting::Beep.to("Off")?);
            }
            let refused = radio.change_settings(folder.file(&format!("{what}.d750")), changes);
            let error = failed(refused.await)?;
            assert!(
                matches!(
                    error.failure(),
                    Failure::Refused(PlanError::Rule { setting, .. }) if *setting == changed
                ),
                "{what}: {error}"
            );
            assert_eq!(was_programmed(&radio), is_programmed, "{what}");
            assert!(memory(&radio) == original, "{what}: nothing was changed");
        }
    }
    assert_eq!(folder.files()?, 0, "there was nothing to save");
    Ok(())
}

/// The changes that give `band` both roles.
pub(super) fn on(band: &str) -> Result<[Change; 2], Box<dyn std::error::Error>> {
    Ok([Setting::ControlBand.to(band)?, Setting::PttBand.to(band)?])
}

/// A radio that holds `mode` for the panel, with `band` as the control band and
/// the PTT band. The display shows it alone when `is_alone` is true.
pub(super) fn gateway(
    mode: &str,
    band: &str,
    is_alone: bool,
) -> Result<Settings, Box<dyn std::error::Error>> {
    let mode = [
        Setting::DvGatewayMode.to(mode)?,
        Setting::DvGatewayInterface.to("USB (Panel)")?,
    ];
    let held = [mode, on(band)?].concat();
    let settings = Settings::new(stored(factory()?.configuration(), &held)?)?;
    if is_alone {
        with_one_band(&settings)
    } else {
        Ok(settings)
    }
}

/// With one band on the display in Direct Mode or Terminal Mode, the radio
/// takes the command that shows the other one, but can refuse the way back.
#[tokio::test(start_paused = true)]
async fn the_band_of_a_gateway_is_changed_in_programming_mode() -> TestResult {
    let folder = Folder::new()?;
    for mode in ["Off", "Direct Mode", "Terminal Mode"] {
        for is_alone in [false, true] {
            for (before, after) in [("A Band", "B Band"), ("B Band", "A Band")] {
                let what = format!("{mode}, alone {is_alone}, {after}");
                let file = |name: &str| folder.file(&format!("{what} {name}.d750"));
                let mut radio = found(Computer::with(&gateway(mode, before, is_alone)?))?;
                let original = memory(&radio);
                let report = radio.change_settings(file("before"), on(after)?).await?;
                assert_eq!(report.changed().len(), 2, "{what}");
                let needs_it = is_alone && mode != "Off";
                assert_eq!(was_programmed(&radio), needs_it, "{what}");
                let _undone = radio
                    .change_settings(file("between"), report.undo())
                    .await
                    .map_err(|error| format!("{what}: {error}"))?;
                assert!(memory(&radio) == original, "{what}: every byte is back");
            }
        }
    }
    Ok(())
}

/// The radio has started with band B alone, and so is no modem. It becomes one
/// with band A.
#[tokio::test(start_paused = true)]
async fn showing_band_a_at_the_port_of_the_modem_has_to_be_allowed() -> TestResult {
    let folder = Folder::new()?;
    let mut computer = Computer::with(&gateway("Terminal Mode", "B Band", true)?);
    computer.ports = vec![port(PANEL, true)];
    let mut radio = found(computer)?;
    let original = memory(&radio);
    let changes = on("A Band")?;
    let refused = radio.change_settings(folder.file("a.d750"), changes.clone());
    let error = failed(refused.await)?;
    assert!(
        error.to_string().contains("Change::allow_disconnect"),
        "{error}"
    );
    assert!(memory(&radio) == original, "nothing was written");
    let allowed = changes.map(Change::allow_disconnect);
    let report = radio
        .change_settings(folder.file("b.d750"), allowed)
        .await?;
    assert_eq!(report.changed().len(), 2);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::ModemOnThisPort)),
        "{error}"
    );
    Ok(())
}

/// Nobody waits for the changes any more, and the radio gets all of them.
#[tokio::test(start_paused = true)]
async fn a_dropped_call_makes_all_changes() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let original = memory(&radio);
    let changes = [Setting::VoxGain.to(7)?, Setting::VoxDelay.to("1000 ms")?];
    let tasks = Handle::current().metrics();
    {
        let mut call = pin!(radio.change_settings(folder.file("before.d750"), changes));
        // Until a task has the changes, and before that has run.
        let is_dropped = poll_fn(|context| match call.as_mut().poll(context) {
            Poll::Pending if tasks.num_alive_tasks() == 0 => Poll::Pending,
            polled => Poll::Ready(polled.is_pending()),
        });
        assert!(is_dropped.await, "it has ended");
    }
    assert!(memory(&radio) == original, "nothing was changed by then");

    assert_eq!(radio.read_setting(Setting::VoxDelay).await?, "1000 ms");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "7");
    assert!(!was_programmed(&radio), "commands did it all");
    Ok(())
}

/// The radio names band A as the PTT band already, and that can be wrong. So
/// the two roles go to band B first, and the connection breaks then.
#[tokio::test(start_paused = true)]
async fn a_break_between_two_changes_of_the_bands_is_put_right() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let original = memory(&radio);
    set_fault(&radio, Fault::BreakOnCommand("BC 1,1"));
    let change = Setting::PttBand.to("A Band")?;
    let call = radio.change_settings(folder.file("before.d750"), [change]);
    let error = failed(call.await)?;
    assert_eq!(error.written(), Written::Partly, "{error}");
    assert!(memory(&radio) == original, "band A has both roles again");
    assert_eq!(opens_and_closes(&radio), (2, 2), "one connection for that");
    Ok(())
}

/// The stop is left for the next call.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_leave_the_bands_changed() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    set_fault(&radio, Fault::BreakOnCommand("BC 1,1"));
    let stop = radio.stop_handle();
    let stops = async {
        while computer.machine().fault.is_some() {
            yield_now().await;
        }
        stop.stop();
    };
    let ptt_band = [Setting::PttBand.to("A Band")?];
    let call = radio.change_settings(folder.file("before.d750"), ptt_band);
    let (ended, ()) = tokio::join!(call, stops);
    let error = failed(ended)?;
    assert_eq!(error.written(), Written::Partly, "{error}");
    assert!(memory(&radio) == original, "band A has both roles again");

    let error = failed(radio.read_status().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_command_cannot_reach_another_profile() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let change = Setting::VoxGain.to(7)?.in_profile(Profile::Pm2);
    let report = radio
        .change_settings(folder.file("before.d750"), [change])
        .await?;
    assert_eq!(report.changed().len(), 1);
    assert!(was_programmed(&radio), "only programming mode gets there");
    let now = radio.read_settings().await?;
    assert_eq!(now.get(Setting::VoxGain), "4");
    assert_eq!(now.get_in(Setting::VoxGain, Profile::Pm2), "7");
    Ok(())
}

#[tokio::test]
async fn one_setting_is_read_either_way() -> TestResult {
    let mut radio = fresh()?;
    assert_eq!(radio.read_setting(Setting::VoxDelay).await?, "500 ms");
    assert!(!was_programmed(&radio), "it has a command");
    assert_eq!(radio.read_setting(Setting::BeepVolume).await?, "Level 5");
    assert!(was_programmed(&radio), "it has none");
    Ok(())
}

#[tokio::test]
async fn nothing_to_change_writes_nothing() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let report = radio
        .change_settings(folder.file("a.d750"), [Setting::Beep.to("On")?])
        .await?;
    assert_eq!(
        report.to_string(),
        "Nothing to change: the radio holds these values already."
    );
    assert_eq!(report.backup_file(), None);
    assert_eq!(taken(&steps_seen), steps(EVERYTHING, false, 0));
    assert_eq!(opens_and_closes(&radio), (2, 2), "a session and a check");
    let report = radio.change_settings(folder.file("a.d750"), []).await?;
    assert_eq!(report.changed(), []);
    assert_eq!(opens_and_closes(&radio), (2, 2), "nothing was asked for");
    assert_eq!(radio.host().machine().writes(), 0);
    assert_eq!(folder.files()?, 0);
    Ok(())
}

#[tokio::test]
async fn what_can_be_refused_early_does_not_reach_the_radio() -> TestResult {
    let folder = Folder::new()?;
    let taken = folder.file("taken.d750");
    std::fs::write(&taken, "mine")?;
    let mut radio = fresh()?;
    let vox = Setting::Vox.to("On (AF)")?;
    let beep = || Setting::BeepVolume.to("Level 3");
    let nowhere = folder.file("none").join("a.d750");
    for (file, changes, message) in [
        (
            folder.file("a.d750"),
            vec![vox],
            "Menu 150 VOX: with On (AF) the radio may transmit by itself or call for help; \
             Change::allow_transmit accepts that; nothing was changed"
                .to_owned(),
        ),
        (
            folder.file("a.d750"),
            vec![beep()?, beep()?],
            "Menu 921 Beep Volume is listed twice; nothing was changed".to_owned(),
        ),
        (
            taken.clone(),
            vec![beep()?],
            format!(
                "the backup {} was not saved: there is a file with this name already; \
                 nothing was changed",
                taken.display()
            ),
        ),
        (
            nowhere.clone(),
            vec![beep()?],
            format!(
                "the backup {} was not saved: its folder does not exist; nothing was changed",
                nowhere.display()
            ),
        ),
    ] {
        let error = failed(radio.change_settings(file, changes).await)?;
        assert_eq!(error.to_string(), message);
        assert_eq!(error.written(), Written::Nothing);
        assert!(!error.needs_power_cycle(), "{message}");
        assert!(error.session().is_none(), "{message}");
    }
    let error = failed(radio.back_up(&taken).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(opens_and_closes(&radio), (0, 0));
    assert_eq!(std::fs::read_to_string(taken)?, "mine");
    Ok(())
}

#[tokio::test]
async fn a_change_that_does_not_fit_the_radio_is_not_written() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let change = Setting::PriorityScan.to("On")?;
    let error = failed(
        radio
            .change_settings(folder.file("before.d750"), [change])
            .await,
    )?;
    assert!(
        matches!(error.failure(), Failure::Refused(PlanError::Rule { .. })),
        "{error}"
    );
    assert_eq!(error.written(), Written::Nothing);
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(radio.host().machine().writes(), 0);
    assert_eq!(folder.files()?, 0);
    let _settings = radio.read_settings().await?;
    Ok(())
}
