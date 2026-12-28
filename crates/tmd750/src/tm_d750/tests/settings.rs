//! Settings, read and changed with commands and in programming mode.

use super::*;
use crate::protocol::mcp::regions;
use crate::radio::programming::SESSION_IDLE_LIMIT;
use crate::radio::session::{Access, Request, Writes};
use crate::tm_d750::session::Planned;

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
/// backup is to be saved.
fn with_a_slow_disk<R>(
    radio: &mut TmD750<Computer>,
    work: impl AsyncFnOnce(&mut TmD750<Computer>) -> R,
) -> io::Result<R> {
    radio.on_progress(|step| {
        if step == SessionStep::SavingBackup {
            drop(tokio::task::spawn_blocking(work_long));
        }
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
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
    let mut radio = fresh()?;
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
