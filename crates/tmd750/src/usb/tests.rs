use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use super::simulator::{Computer, Fault, MASS_STORAGE, port, steps};
use super::*;
use crate::protocol::mcp::regions;
use crate::radio::{Progress, SESSION_IDLE_LIMIT};
use crate::settings::Menu;
use crate::settings::fixture::{factory, stored};
use crate::types::{Band, Profile};

mod kiss;
mod memory;
mod startup_picture;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The pages of a complete backup.
const EVERYTHING: usize = 1138;

/// A folder for the files of one test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kenwood-tmd750-usb-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder)?;
        Ok(Self(folder))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// How many files the test has left here.
    fn files(&self) -> io::Result<usize> {
        Ok(std::fs::read_dir(&self.0)?.count())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.0);
    }
}

/// The radio in `computer`, found by its USB port.
fn found(computer: Computer) -> Result<UsbRadio<Computer>, FindError> {
    UsbRadio::find_with(computer)
}

/// A radio as it leaves the factory.
fn fresh() -> Result<UsbRadio<Computer>, Box<dyn std::error::Error>> {
    Ok(found(Computer::with(&factory()?))?)
}

/// Record the steps of every later call.
fn watch(radio: &mut UsbRadio<Computer>) -> Arc<Mutex<Vec<SessionStep>>> {
    let steps = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&steps);
    radio.on_progress(move |step| {
        if let Ok(mut steps) = record.lock() {
            steps.push(step);
        }
    });
    steps
}

/// The steps recorded so far, which are then forgotten.
fn taken(steps: &Mutex<Vec<SessionStep>>) -> Vec<SessionStep> {
    steps
        .lock()
        .map(|mut steps| std::mem::take(&mut *steps))
        .unwrap_or_default()
}

fn memory(radio: &UsbRadio<Computer>) -> Vec<u8> {
    radio.host().machine().memory.clone()
}

fn set_fault(radio: &UsbRadio<Computer>, fault: Fault) {
    radio.host().machine().fault = Some(fault);
}

/// Whether the radio was in programming mode at any time.
fn was_programmed(radio: &UsbRadio<Computer>) -> bool {
    let machine = radio.host().machine();
    machine.heard.iter().any(|line| line == "0M PROGRAM")
}

/// A plan can be made from settings that were read earlier and written in a
/// session of one's own. Its guarded pages keep it from a radio on which another
/// profile was selected since; the changed pages alone do not.
#[tokio::test]
async fn an_old_plan_needs_the_radio_it_was_made_for() -> TestResult {
    let settings = factory()?;
    let plan = settings.plan([Setting::BeepVolume.to("Level 3")?])?;
    for (profile, pages, goes_through) in [
        (Profile::PmOff, plan.guarded_replacements(), true),
        (Profile::Pm1, plan.guarded_replacements(), false),
        (Profile::Pm1, plan.replacements(), true),
    ] {
        let recalled = Setting::ActiveProfile.to(profile)?;
        let now = Settings::new(stored(settings.configuration(), &[recalled])?)?;
        let mut computer = Computer::with(&now);
        let port = port("/dev/cu.usbmodem101", false);
        let mut radio = Radio::new(computer.open(&port, DEFAULT_BAUD)?);
        let _identity = radio.identify().await?;
        let mut session = radio.enter_mcp().await?;
        let written = session
            .compare_exchange_pages(pages, |_page| async { Ok(()) }, |_progress| async {})
            .await;
        session.exit().await?;
        assert_eq!(written.is_ok(), goes_through, "{profile}: {written:?}");
        assert_eq!(
            computer.machine().writes(),
            usize::from(goes_through),
            "{profile}"
        );
    }
    Ok(())
}

/// Two settings on different pages, neither with a command.
fn two_pages() -> Result<[Change; 2], crate::settings::InvalidValue> {
    Ok([
        Setting::BeepVolume.to("Level 3")?,
        Setting::AprsStatusText1.to("Hello")?,
    ])
}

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

    let undo = report.undo().to_vec();
    let undone = radio
        .change_settings(folder.file("between.d750"), undo)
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
fn kept_alive(radio: &UsbRadio<Computer>) -> usize {
    let address = regions::SMALLEST_PAGE.address().as_u32();
    let read = format!("R {address:06X}");
    let heard = &radio.host().machine().heard;
    heard.iter().filter(|line| **line == read).count() - 1
}

#[tokio::test]
async fn slow_planning_does_not_end_the_session() -> TestResult {
    let mut radio = fresh()?;
    let plan = |_identity, pages: Vec<(Page, Vec<u8>)>| {
        work_long();
        let nothing = Writes {
            backup: None,
            replacements: Vec::new(),
            returns: true,
        };
        Ok((nothing, pages.len()))
    };
    let pages = [regions::SMALLEST_PAGE];
    let finished = radio
        .session(Access::Read, &pages, Further::NONE, plan)
        .await;
    let (planned, concluded) = radio.conclude(finished);
    assert_eq!((planned, concluded?), (Some(1), None));
    assert!(kept_alive(&radio) > 1, "again and again");

    let address = regions::SMALLEST_PAGE.address().as_u32();
    let mut breaks = fresh()?;
    set_fault(&breaks, Fault::BreakOnSecondRead(address));
    let finished = breaks
        .session(Access::Read, &pages, Further::NONE, plan)
        .await;
    let error = failed(breaks.conclude(finished).1)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::Transport(_))),
        "{error}"
    );
    Ok(())
}

/// Do `work` on a runtime whose only thread for files is busy for long when the
/// backup is to be saved.
fn with_a_slow_disk<R>(
    radio: &mut UsbRadio<Computer>,
    work: impl AsyncFnOnce(&mut UsbRadio<Computer>) -> R,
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
    set_fault(&radio, Fault::BreakOnSecondRead(address));
    let error = failed(with_a_slow_disk(&mut radio, async |radio| {
        radio.back_up(&backup).await
    })?)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::Transport(_))),
        "{error}"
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
    let undo = report.undo().to_vec();
    let _undone = radio
        .change_settings(folder.file("before.d750"), undo)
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
    assert_eq!(radio.host().machine().opens, 2, "a session and a check");
    let report = radio.change_settings(folder.file("a.d750"), []).await?;
    assert_eq!(report.changed(), []);
    assert_eq!(radio.host().machine().opens, 2, "nothing was asked for");
    assert_eq!(radio.host().machine().writes(), 0);
    assert_eq!(folder.files()?, 0);
    Ok(())
}

/// The error of a call that has to fail.
fn failed<T>(result: Result<T, UsbRadioError>) -> Result<UsbRadioError, &'static str> {
    result.err().ok_or("the call has to fail")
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
    assert_eq!(radio.host().machine().opens, 0);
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

#[tokio::test]
async fn a_break_while_writing_leaves_the_way_back() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    set_fault(&radio, Fault::BreakAfterWrites(1));
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(error.written(), Written::Partly);
    assert!(error.needs_power_cycle(), "the radio waits for a page");
    assert_eq!(error.backup_file(), Some(backup.as_path()));
    assert_eq!(error.undo().len(), 2);
    assert_eq!(
        error.to_string(),
        format!(
            "transport read failed: broken pipe; some of the changes may be made; \
             the backup is {}; turn the radio off and on before the next call",
            backup.display()
        )
    );
    let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
    assert_eq!(saved.differences(&factory()?), []);
    Ok(())
}

#[tokio::test]
async fn memory_that_changed_in_the_meantime_is_left_alone() -> TestResult {
    let folder = Folder::new()?;
    let plan = factory()?.plan(two_pages()?)?;
    let last = plan.replacements().last().ok_or("two pages")?.page();
    let mut radio = fresh()?;
    set_fault(&radio, Fault::Changes(last.address().as_u32()));
    let backup = folder.file("before.d750");
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "the radio changed its memory after it was read; try again; nothing was changed; \
             the backup is {}",
            backup.display()
        )
    );
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(error.undo(), []);
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(
        radio.host().machine().writes(),
        0,
        "not even the first page"
    );
    Ok(())
}

#[tokio::test]
async fn a_file_that_appears_in_the_meantime_is_kept() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    let appearing = backup.clone();
    radio.on_progress(move |step| {
        if step == SessionStep::SavingBackup {
            let _written = std::fs::write(&appearing, "mine");
        }
    });
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(error.backup_file(), None, "the file is not the backup");
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(radio.host().machine().writes(), 0);
    assert_eq!(std::fs::read_to_string(&backup)?, "mine");
    Ok(())
}

#[tokio::test]
async fn a_failure_after_writing_says_that_the_changes_are_made() -> TestResult {
    for (fault, power_cycle, message) in [
        (
            Fault::ExitUnanswered,
            true,
            "turn the radio off and on before the next call",
        ),
        (
            Fault::PortStaysAway,
            false,
            "the radio does not answer after programming mode",
        ),
        (Fault::CloseFails, false, "the connection was not closed"),
    ] {
        let folder = Folder::new()?;
        let backup = folder.file("before.d750");
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
        assert_eq!(error.written(), Written::Everything, "{fault:?}");
        assert_eq!(error.needs_power_cycle(), power_cycle, "{fault:?}");
        assert_eq!(error.backup_file(), Some(backup.as_path()), "{fault:?}");
        assert_eq!(error.undo().len(), 2, "{fault:?}");
        assert!(error.to_string().contains(message), "{error}");
        assert!(
            error
                .to_string()
                .contains("; the changes were made before that"),
            "{error}"
        );
        assert!(error.session().is_some(), "{fault:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_while_reading_changed_nothing() -> TestResult {
    for (fault, power_cycle) in [
        (Fault::PortBusy, false),
        (Fault::ExitUnanswered, true),
        (Fault::PortStaysAway, false),
        (Fault::CloseFails, false),
    ] {
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        let error = failed(radio.read_settings().await)?;
        assert_eq!(error.written(), Written::Nothing, "{fault:?}");
        assert_eq!(error.needs_power_cycle(), power_cycle, "{fault:?}");
        assert_eq!(error.backup_file(), None, "{fault:?}");
    }
    let mut radio = fresh()?;
    set_fault(&radio, Fault::PortBusy);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    let text = "failed to open serial port at /dev/cu.usbmodem101: resource busy; \
                nothing was changed";
    assert_eq!(error.to_string(), text);
    assert_eq!(format!("{error:?}"), format!("UsbRadioError({text:?})"));
    Ok(())
}

#[tokio::test]
async fn a_command_that_fails_later_keeps_what_was_made() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    set_fault(&radio, Fault::CloseFails);
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), [Setting::VoxGain.to(7)?])
            .await,
    )?;
    assert_eq!(error.written(), Written::Everything);
    assert_eq!(error.undo().len(), 1);
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), [Setting::VoxGain.to(7)?])
            .await,
    )?;
    assert_eq!(error.written(), Written::Nothing, "it was 7 already");
    assert_eq!(error.undo(), []);
    Ok(())
}

#[tokio::test]
async fn mass_storage_ends_without_waiting_for_the_port() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let change = Setting::UsbFunction.to("Mass Storage")?.allow_disconnect();
    let report = radio
        .change_settings(folder.file("before.d750"), [change])
        .await?;
    assert_eq!(report.changed().len(), 1);
    assert_eq!(
        radio.host().machine().memory.get(0x5_0547),
        Some(&MASS_STORAGE)
    );
    let mut expected = steps(EVERYTHING, true, 1);
    let _restarting = expected.pop();
    assert_eq!(taken(&steps_seen), expected);
    assert_eq!(radio.host().machine().opens, 1);
    assert!(
        matches!(
            found(Computer {
                machine: Arc::clone(&radio.host().machine),
                ports: Vec::new(),
                elapsed: std::time::Duration::ZERO,
            }),
            Err(FindError::NoRadio)
        ),
        "the port is gone"
    );
    Ok(())
}

#[tokio::test]
async fn writing_needs_a_known_firmware_and_the_gateway_off() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    radio.host().machine().firmware = "1.00";
    let [beep, status] = two_pages()?;
    for changes in [vec![beep, status], vec![Setting::VoxGain.to(7)?]] {
        let error = failed(radio.change_settings(folder.file("a.d750"), changes).await)?;
        assert!(
            matches!(
                error.failure(),
                Failure::Radio(Error::UnsupportedWriteTarget { .. })
            ),
            "{error}"
        );
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert_eq!(error.undo(), []);
    }
    radio.host().machine().firmware = "1.02";
    radio.host().machine().gateway = 2;
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), two_pages()?)
            .await,
    )?;
    assert_eq!(
        error.to_string(),
        "DV Gateway Mode (Menu 650) is Terminal and has to be Off; nothing was changed"
    );
    assert!(!was_programmed(&radio), "both were refused before that");
    radio.host().machine().firmware = "1.03";
    assert_eq!(
        radio.read_settings().await?.get(Setting::BeepVolume),
        "Level 5",
        "reading needs neither"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_stops_before_it_writes() -> TestResult {
    let folder = Folder::new()?;
    let reading = |done| {
        SessionStep::Reading(Progress {
            done,
            total: EVERYTHING,
        })
    };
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
        if matches!(step, SessionStep::Writing(Progress { done: 1, .. })) {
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

#[tokio::test]
async fn a_backup_puts_everything_back() -> TestResult {
    let folder = Folder::new()?;
    let old = folder.file("old.d750");
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let configuration = radio.back_up(&old).await?;
    assert!(configuration.is_standard(), "the file holds everything");
    assert_eq!(taken(&steps_seen), {
        let mut expected = steps(EVERYTHING, true, 0);
        expected.truncate(EVERYTHING + 1);
        expected.push(SessionStep::Restarting);
        expected
    });
    let original = memory(&radio);
    let nothing = radio.restore(folder.file("none.d750"), &old).await?;
    assert_eq!(
        nothing.to_string(),
        "Nothing to restore: the radio holds this already."
    );
    assert_eq!(folder.files()?, 1, "nothing was worth a backup");

    let _report = radio
        .change_settings(
            folder.file("change.d750"),
            [
                Setting::BeepVolume.to("Level 3")?,
                Setting::TxInhibit.to("On")?,
                Setting::TxInhibit.to("On")?.in_profile(Profile::Pm4),
            ],
        )
        .await?;
    let channel = 0x4000;
    if let Some(byte) = radio.host().machine().memory.get_mut(channel) {
        *byte ^= 1;
    }
    let before = folder.file("before.d750");
    let report = radio.restore(&before, &old).await?;
    assert_eq!(
        report.to_string(),
        format!(
            "Menu 921 Beep Volume: Level 3 -> Level 5\n\
             Memory channels, lists or band states were restored.\n\
             Kept Menu 110 TX Inhibit: On (the file has Off)\n\
             Kept Menu 110 TX Inhibit in PM4: On (the file has Off)\n\
             The settings from before are in {}.",
            before.display()
        )
    );
    assert!(report.memory_changed(), "a channel was changed");
    let changes: Vec<Change> = report
        .kept()
        .iter()
        .filter_map(|kept| kept.to_change().map(Change::allow_transmit))
        .collect();
    let _report = radio
        .change_settings(folder.file("kept.d750"), changes)
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn a_file_cannot_make_the_radio_call_for_help() -> TestResult {
    let folder = Folder::new()?;
    let emergency = Setting::AprsPositionComment
        .to("EMERGENCY!")?
        .allow_transmit()
        .in_profile(Profile::Pm3);
    let other = Setting::AprsPositionComment.to("Special")?;
    let louder = Setting::BeepVolume.to("Level 7")?;
    let settings = factory()?;
    let foreign = stored(settings.configuration(), &[emergency, other, louder])?;
    let file = D750File::from_configuration(&foreign, D750Layout::Radio, UnreadFill::Erased)?;
    let path = folder.file("foreign.d750");
    std::fs::write(&path, file.to_bytes())?;
    let mut radio = fresh()?;
    let report = radio.restore(folder.file("before.d750"), &path).await?;
    assert_eq!(report.changed().len(), 2);
    let [kept] = report.kept() else {
        return Err(format!("one setting is kept: {report}").into());
    };
    assert_eq!(
        kept.to_string(),
        "Menu 502 APRS Position Comment in PM3: In Service -> EMERGENCY!"
    );
    let now = radio.read_settings().await?;
    let comment = |profile| now.get_in(Setting::AprsPositionComment, profile);
    assert_eq!(comment(Profile::Pm3), "In Service");
    assert_eq!(comment(Profile::PmOff), "Special");
    Ok(())
}

#[tokio::test]
async fn a_file_that_cannot_be_restored_does_not_reach_the_radio() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let missing = folder.file("missing.d750");
    let error = failed(radio.restore(folder.file("a.d750"), &missing).await)?;
    let start = format!("{} was not read: ", missing.display());
    assert!(error.to_string().starts_with(&start), "{error}");
    let text = folder.file("text.d750");
    std::fs::write(&text, "no settings")?;
    let error = failed(radio.restore(folder.file("a.d750"), &text).await)?;
    let start = format!("{} cannot be restored: ", text.display());
    assert!(error.to_string().starts_with(&start), "{error}");
    let good = folder.file("good.d750");
    let _configuration = radio.back_up(&good).await?;
    let opens = radio.host().machine().opens;
    let error = failed(radio.restore(&text, &good).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(radio.host().machine().opens, opens);
    Ok(())
}

#[tokio::test]
async fn a_connection_takes_commands() -> TestResult {
    let mut radio = fresh()?;
    let mut connection = radio.connect().await?;
    assert_eq!(connection.get_vox_gain().await?.as_raw(), 4);
    drop(connection);
    radio.host().machine().firmware = "";
    let error = failed(radio.connect().await)?;
    assert_eq!(error.written(), Written::Nothing);
    assert!(matches!(error.failure(), Failure::Radio(_)), "{error}");
    Ok(())
}

/// A `main` function that returns an error prints its `Debug` form.
#[test]
fn a_program_that_ends_with_an_error_prints_its_message() -> TestResult {
    fn printed<T>(result: Result<T, impl std::error::Error>) -> Result<String, &'static str> {
        let error = result.err().ok_or("it did not fail")?;
        let printed = format!("{error:?}");
        assert!(printed.contains(&error.to_string()), "{printed}");
        Ok(printed)
    }

    let settings = factory()?;
    let mut computer = Computer::with(&settings);
    computer.ports.clear();
    assert!(printed(found(computer))?.starts_with("FindError(\"no TM-D750 was found on USB"));
    assert_eq!(
        printed(Setting::BeepVolume.to("Loud"))?,
        "InvalidValue(\"Menu 921 Beep Volume accepts Level 1 to Level 7\")"
    );
    let _text = printed("beep volum".parse::<Setting>())?;
    let _text = printed("PM9".parse::<Profile>())?;
    let _text = printed(Menu::new("000"))?;
    let _text = printed(Settings::from_d750(b"no such file"))?;
    let _text = printed(settings.plan([Setting::Vox.to("On (AF)")?]))?;
    Ok(())
}

/// The status is read and followed with commands. The radio is not disturbed, and
/// the port is closed again.
#[tokio::test(start_paused = true)]
async fn the_status_is_read_and_followed() -> TestResult {
    let mut radio = fresh()?;
    let status = radio.read_status().await?;
    assert_eq!(
        status.band(Band::A).frequency().to_string(),
        "145.190000 MHz"
    );
    assert_eq!(radio.host().machine().closes, 1);

    let mut live = radio.watch().await?;
    assert_eq!(live.status(), &status);
    radio.host().machine().gateway = 1;
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "DV Gateway: Off -> Direct");
    assert!(!was_programmed(&radio), "commands do it all");
    Ok(())
}

#[tokio::test]
async fn the_position_is_read() -> TestResult {
    const DATA: &str = "GS 1,0,0,0,1,0\r\
        $GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n\
        $GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";
    let mut radio = fresh()?;
    let _off = radio.host().machine().readings.insert("GP", "GP 0,0");
    let error = failed(radio.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::GpsOff)),
        "{error}"
    );
    let _on = radio.host().machine().readings.insert("GP", "GP 1,1");
    let _data = radio.host().machine().readings.insert("GS", DATA);
    let fix = radio.read_position().await?.ok_or("a fix")?;
    assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
    let (opens, closes) = {
        let machine = radio.host().machine();
        (machine.opens, machine.closes)
    };
    assert_eq!((opens, closes), (2, 2));
    assert!(!was_programmed(&radio), "commands do it all");
    Ok(())
}

#[tokio::test]
async fn a_status_that_cannot_be_read_leaves_no_open_port() -> TestResult {
    let mut radio = fresh()?;
    let _before = radio.host().machine().readings.insert("BT", "BT 7");
    let read = failed(radio.read_status().await)?;
    let watched = failed(radio.watch().await)?;
    for error in [read, watched] {
        assert!(matches!(error.failure(), Failure::Radio(_)), "{error}");
        assert_eq!(error.written(), Written::Nothing);
    }
    let (opens, closes) = {
        let machine = radio.host().machine();
        (machine.opens, machine.closes)
    };
    assert_eq!((opens, closes), (2, 2));

    let _before = radio.host().machine().readings.insert("BT", "BT 0");
    set_fault(&radio, Fault::CloseFails);
    let error = failed(radio.read_status().await)?;
    assert!(matches!(error.failure(), Failure::Close(_)), "{error}");
    Ok(())
}

#[tokio::test]
async fn the_panel_has_to_be_steady_first() -> TestResult {
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port("/dev/cu.usbmodem0x001", true)];
    let mut radio = found(computer)?;
    let steps_seen = watch(&mut radio);
    let _settings = radio.read_settings().await?;
    let steps = taken(&steps_seen);
    assert_eq!(steps.first(), Some(&SessionStep::Settling));
    let quiet = crate::radio::readiness::SETTLE_QUIET;
    assert!(
        radio.host().elapsed >= quiet,
        "it waited before the session"
    );
    let after_session = radio.host().elapsed;
    let _connection = radio.connect().await?;
    assert!(
        radio.host().elapsed >= after_session + quiet,
        "the port goes away once more after a session"
    );
    let steady = radio.host().elapsed;
    let _connection = radio.connect().await?;
    assert_eq!(radio.host().elapsed, steady, "it is steady now");
    Ok(())
}

#[test]
fn a_radio_is_found_by_its_ports() -> TestResult {
    let main = || port("/dev/cu.usbmodem101", false);
    let panel = || port("/dev/cu.usbmodem0x001", true);
    let other = SerialCandidate {
        path: "/dev/cu.usbmodem1101".to_owned(),
        vid: Some(0x2166),
        pid: Some(0x9023),
    };
    let settings = factory()?;
    let with = |ports: Vec<SerialCandidate>| {
        let mut computer = Computer::with(&settings);
        computer.ports = ports;
        computer
    };
    let both = vec![other.clone(), panel(), main()];
    assert_eq!(found(with(both.clone()))?.port(), "/dev/cu.usbmodem101");
    let only_panel = vec![other.clone(), panel()];
    assert_eq!(found(with(only_panel))?.port(), "/dev/cu.usbmodem0x001");
    let error = found(with(vec![other])).err().ok_or("no TM-D750")?;
    assert!(matches!(error, FindError::NoRadio), "{error}");
    let second = port("/dev/cu.usbmodem201", false);
    let error = found(with(vec![main(), panel(), second])).err();
    let error = error.ok_or("two main units")?;
    assert_eq!(
        error.to_string(),
        "more than one TM-D750 was found, at /dev/cu.usbmodem101, /dev/cu.usbmodem201; \
         name one with UsbRadio::at"
    );
    let named = UsbRadio::at_with(with(both.clone()), "/dev/cu.usbmodem0x001")?;
    assert_eq!(named.port(), "/dev/cu.usbmodem0x001");
    for wrong in ["/dev/cu.usbmodem1101", "/dev/cu.nothing"] {
        let error = UsbRadio::at_with(with(both.clone()), wrong).err();
        let error = error.ok_or("no port of a TM-D750")?;
        assert_eq!(
            error.to_string(),
            format!("{wrong} is no USB port of a TM-D750")
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_call_runs_in_a_task_of_its_own() -> TestResult {
    let mut radio = fresh()?;
    let task = tokio::spawn(async move { radio.read_setting(Setting::VoxGain).await });
    assert_eq!(task.await??, "4");
    Ok(())
}

/// Every call on a real port can move between threads. This only has to compile.
const _: fn(UsbRadio) = |mut radio| {
    let _task = tokio::spawn(async move {
        let _connection = radio.connect().await?;
        let _settings = radio.read_settings().await?;
        let _value = radio.read_setting(Setting::Beep).await?;
        let _status = radio.read_status().await?;
        let _event = radio.watch().await?.next().await;
        let mut kiss = radio.enter_kiss(Band::A).await?;
        let _received = kiss.receive().await;
        let _connection = kiss.exit().await;
        let _report = radio.change_settings("a.d750", []).await?;
        let _configuration = radio.back_up("b.d750").await?;
        let _report = radio.restore("c.d750", "b.d750").await?;
        Ok::<(), UsbRadioError>(())
    });
};
