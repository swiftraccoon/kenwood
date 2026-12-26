use std::io;
use std::sync::atomic::AtomicUsize;

use super::simulator::{Computer, Fault, MASS_STORAGE, port, steps};
use super::*;
use crate::error::{Error, McpError};
use crate::protocol::mcp::regions;
use crate::radio::{Progress, SESSION_IDLE_LIMIT};
use crate::settings::fixture::{factory, stored};
use crate::settings::{Menu, PlanError, SettingsError};
use crate::types::{Band, Profile, ResetKind};

mod ending;
mod kiss;
mod memory;
mod ports;
mod reset;
mod startup_picture;
mod terminal;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The pages of a complete backup.
const EVERYTHING: usize = 1138;

/// A folder for the files of one test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kenwood-tmd750-tm_d750-{}-{number}", std::process::id());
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
fn found(computer: Computer) -> Result<TmD750<Computer>, FindError> {
    TmD750::find_with(computer)
}

/// A radio as it leaves the factory.
fn fresh() -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    Ok(found(Computer::with(&factory()?))?)
}

/// The port of the main unit in most tests.
const MAIN_UNIT: &str = "/dev/cu.usbmodem101";

/// The port of the panel.
const PANEL: &str = "/dev/cu.usbmodem0x001";

/// A computer with a radio as it leaves the factory, connected by both of its
/// ports.
fn both() -> Result<Computer, Box<dyn std::error::Error>> {
    let mut computer = Computer::with(&factory()?);
    computer.ports.push(port(PANEL, true));
    Ok(computer)
}

/// Record the steps of every later call.
fn watch(radio: &mut TmD750<Computer>) -> Arc<Mutex<Vec<SessionStep>>> {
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

fn memory(radio: &TmD750<Computer>) -> Vec<u8> {
    radio.host().machine().memory.clone()
}

fn set_fault(radio: &TmD750<Computer>, fault: Fault) {
    radio.host().machine().fault = Some(fault);
}

/// What the radio heard so far.
fn heard(radio: &TmD750<Computer>) -> Vec<String> {
    radio.host().machine().heard.clone()
}

/// Whether the radio was in programming mode at any time.
fn was_programmed(radio: &TmD750<Computer>) -> bool {
    heard(radio).iter().any(|line| line == "0M PROGRAM")
}

/// How often a port was opened and closed.
fn opens_and_closes(radio: &TmD750<Computer>) -> (usize, usize) {
    let machine = radio.host().machine();
    (machine.opens, machine.closes)
}

/// The error of a call that has to fail.
fn failed<T>(result: Result<T, TmD750Error>) -> Result<TmD750Error, &'static str> {
    result.err().ok_or("the call has to fail")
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
    let [uncertain] = error.uncertain() else {
        return Err(format!("the last page holds one setting: {error}").into());
    };
    assert_eq!(uncertain.setting(), Setting::AprsStatusText1);
    assert_eq!(uncertain.after(), "Hello");
    assert_eq!(
        error.to_string(),
        format!(
            "the radio did not confirm the last change; some of the changes were made; \
             {} holds its old or its new value; the backup is {}; \
             turn the radio off and on, then read the settings or restore the backup",
            Setting::AprsStatusText1,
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
            "the radio changed its memory after it was read; nothing was changed; \
             the backup is {}; try again",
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
async fn a_change_that_the_radio_does_not_keep_is_an_error() -> TestResult {
    let folder = Folder::new()?;
    let plan = factory()?.plan(two_pages()?)?;
    let first = plan.replacements().first().ok_or("two pages")?.page();
    let mut radio = fresh()?;
    set_fault(&radio, Fault::Forgets(first.address().as_u32()));
    let backup = folder.file("before.d750");
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "the radio does not hold what was written to it; {} holds its old or its new value; \
             the backup is {}; read the settings to see what the radio holds, or restore the \
             backup",
            Setting::BeepVolume,
            backup.display()
        )
    );
    assert_eq!(error.written(), Written::Partly);
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(
        radio.host().machine().writes(),
        2,
        "once more, and no other page"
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
    for (fault, power_cycle, reason, advice) in [
        (
            Fault::ExitUnanswered,
            true,
            "the radio stopped answering after the last change",
            "; turn the radio off and on",
        ),
        (
            Fault::PortStaysAway,
            false,
            "the port of the radio has not come back after its restart",
            "; check the cable, or turn the radio off and on",
        ),
        (
            Fault::HostFails,
            false,
            "the connection is closed, but the host did not finish its work on it: \
             the record was not written",
            "",
        ),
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
        assert_eq!(error.uncertain(), [], "{fault:?}");
        assert_eq!(
            error.to_string(),
            format!(
                "{reason}; the changes were made; the backup is {}{advice}",
                backup.display()
            )
        );
        assert!(error.session().is_some(), "{fault:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_while_reading_changed_nothing() -> TestResult {
    for (fault, power_cycle) in [
        (Fault::PortBusy(UsbRole::MainUnit), false),
        (Fault::ExitUnanswered, true),
        (Fault::PortStaysAway, false),
        (Fault::HostFails, false),
    ] {
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        let error = failed(radio.read_settings().await)?;
        assert_eq!(error.written(), Written::Nothing, "{fault:?}");
        assert_eq!(error.needs_power_cycle(), power_cycle, "{fault:?}");
        assert_eq!(error.backup_file(), None, "{fault:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_command_that_fails_later_keeps_what_was_made() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    set_fault(&radio, Fault::HostFails);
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

/// A connection that does not close properly is dropped, and what was done on it
/// is done.
#[tokio::test]
async fn a_failure_to_close_is_none_of_the_call() -> TestResult {
    let folder = Folder::new()?;
    let failing = || -> Result<_, Box<dyn std::error::Error>> {
        let radio = fresh()?;
        set_fault(&radio, Fault::CloseFails);
        Ok(radio)
    };
    let report = failing()?
        .change_settings(folder.file("before.d750"), two_pages()?)
        .await?;
    assert_eq!(report.changed().len(), 2);
    assert_eq!(failing()?.read_setting(Setting::VoxGain).await?, "4");
    let _status = failing()?.read_status().await?;
    Ok(())
}

#[tokio::test]
async fn writing_needs_a_known_firmware() -> TestResult {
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
    assert!(!was_programmed(&radio), "both were refused before that");
    assert_eq!(
        radio.read_settings().await?.get(Setting::BeepVolume),
        "Level 5",
        "reading works with any"
    );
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
    assert_eq!(taken(&steps_seen), steps(EVERYTHING, true, 0));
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
    let opens = opens_and_closes(&radio);
    let error = failed(radio.restore(&text, &good).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(opens_and_closes(&radio), opens);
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
    let _text = printed(Err::<(), _>(TmD750Error::from(Failure::Stopped)))?;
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
    assert_eq!(opens_and_closes(&radio), (1, 1));

    let mut live = radio.watch().await?;
    assert_eq!(live.status(), &status);
    radio.host().machine().gateway = 1;
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "DV Gateway: Off -> Direct");
    assert!(!was_programmed(&radio), "commands do it all");
    Ok(())
}

/// Menu 982 names the port that gets the data of the receiver.
#[tokio::test(start_paused = true)]
async fn the_position_is_read_at_either_port() -> TestResult {
    let mut radio = found(both()?)?;
    let _off = radio.host().machine().readings.insert("GP", "GP 0,0");
    let error = failed(radio.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::GpsOff)),
        "{error}"
    );
    assert_eq!(opens_and_closes(&radio), (1, 1), "no other port tried");
    for (gps_port, ports) in [(UsbRole::MainUnit, 1), (UsbRole::OperationPanel, 2)] {
        let mut radio = found(both()?)?;
        radio.host().machine().gps_port = Some(gps_port);
        let fix = radio.read_position().await?.ok_or("a fix")?;
        assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
        assert_eq!(opens_and_closes(&radio), (ports, ports), "{gps_port:?}");
        assert_eq!(radio.port(), MAIN_UNIT, "the port for commands stays");
        assert!(!was_programmed(&radio), "commands do it all");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_position_that_goes_elsewhere_is_an_error() -> TestResult {
    let elsewhere = "no GPS data came within 5s; Menu 982 names the port that gets it; nothing \
                     was changed; set the menu to USB (Main Unit), USB (Panel) or Bluetooth, \
                     whichever the computer is connected to";
    let mut main_unit_only = fresh()?;
    main_unit_only.host().machine().gps_port = Some(UsbRole::OperationPanel);
    let mut to_bluetooth = found(both()?)?;
    to_bluetooth.host().machine().gps_port = None;
    let mut another_radio = found(both()?)?;
    another_radio.host().machine().gps_port = Some(UsbRole::OperationPanel);
    another_radio.host().machine().panel_serial = "B7654321";
    for (radio, ports) in [
        (&mut main_unit_only, 1),
        (&mut to_bluetooth, 2),
        (&mut another_radio, 2),
    ] {
        let error = failed(radio.read_position().await)?;
        assert_eq!(error.to_string(), elsewhere);
        assert_eq!(opens_and_closes(radio), (ports, ports), "all closed");
    }

    let mut busy = found(both()?)?;
    busy.host().machine().gps_port = Some(UsbRole::OperationPanel);
    set_fault(&busy, Fault::PortBusy(UsbRole::OperationPanel));
    let error = failed(busy.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::OtherPortInUse { port } if port == PANEL),
        "{error}"
    );

    let mut stopped = found(both()?)?;
    stopped.host().machine().gps_port = Some(UsbRole::OperationPanel);
    stopped.stop_when(tokio::time::sleep(std::time::Duration::from_secs(2)));
    let error = failed(stopped.read_position().await)?;
    assert_eq!(error.to_string(), "stopped; nothing was changed");
    assert_eq!(opens_and_closes(&stopped), (1, 1), "no other port tried");
    Ok(())
}

/// The radio sends the data of its receiver only for the time of a call. The next
/// call waits until a dropped one has ended that.
#[tokio::test(start_paused = true)]
async fn a_dropped_call_ends_the_gps_data() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().gps_port = None;
    let _before = radio.host().machine().readings.insert("GP", "GP 1,0");
    let two_seconds = std::time::Duration::from_secs(2);
    let dropped = tokio::time::timeout(two_seconds, radio.read_position()).await;
    assert!(dropped.is_err(), "it waits for the data");
    assert_eq!(
        heard(&radio).last().map(String::as_str),
        Some("GP"),
        "read back"
    );
    assert!(heard(&radio).contains(&"GP 1,1".to_owned()), "it is on");
    let status = radio.read_status().await?;
    assert!(!status.gps().pc_output, "it is off again");
    assert_eq!(opens_and_closes(&radio), (2, 2), "all closed");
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
    assert_eq!(opens_and_closes(&radio), (2, 2));
    Ok(())
}

/// The port that was asked for is taken, whatever else is connected.
#[test]
fn a_radio_is_found_by_one_of_its_ports() -> TestResult {
    let at =
        |role| TmD750::find_port_with(both()?, role).map_err(Box::<dyn std::error::Error>::from);
    assert_eq!(at(UsbRole::MainUnit)?.port(), MAIN_UNIT);
    assert_eq!(at(UsbRole::OperationPanel)?.port(), PANEL);

    let settings = factory()?;
    for (ports, role, text) in [
        (
            vec![port(MAIN_UNIT, false)],
            UsbRole::OperationPanel,
            "no TM-D750 was found at the USB port of its operation panel: connect it and turn the \
             radio on",
        ),
        (
            vec![port(PANEL, true)],
            UsbRole::MainUnit,
            "no TM-D750 was found at the USB port of its main unit: connect it and turn the radio \
             on",
        ),
        (
            vec![port(MAIN_UNIT, false), port(PANEL, true)],
            UsbRole::MassStorage,
            "a TM-D750 that is a drive has no port for commands: set Menu 980 to COM+AF In/Out",
        ),
        (
            vec![
                port(MAIN_UNIT, false),
                port(PANEL, true),
                port("COM5", true),
            ],
            UsbRole::OperationPanel,
            "more than one TM-D750 was found, at /dev/cu.usbmodem0x001, COM5; name one with \
             TmD750::at",
        ),
    ] {
        let mut computer = Computer::with(&settings);
        computer.ports = ports;
        let error = TmD750::find_port_with(computer, role).err();
        assert_eq!(error.ok_or("no such port")?.to_string(), text);
    }
    Ok(())
}

/// Linux has links to its serial ports whose names do not change.
#[cfg(unix)]
#[tokio::test]
async fn a_port_is_named_by_a_symbolic_link() -> TestResult {
    let folder = Folder::new()?;
    let device = folder.file("ttyACM0");
    let link = folder.file("usb-JVC_KENWOOD_TM-D750-if00");
    std::fs::write(&device, "")?;
    std::os::unix::fs::symlink(&device, &link)?;
    let path = std::fs::canonicalize(&device)?;
    let path = path.to_str().ok_or("a path")?;
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port(path, false)];
    let mut radio = TmD750::at_with(computer, link.to_str().ok_or("a path")?)?;
    assert_eq!(radio.port(), path, "the port itself, which is listed");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[test]
fn a_radio_is_found_by_its_ports() -> TestResult {
    let main = || port(MAIN_UNIT, false);
    let panel = || port(PANEL, true);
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
    assert_eq!(found(with(both.clone()))?.port(), MAIN_UNIT);
    let only_panel = vec![other.clone(), panel()];
    assert_eq!(found(with(only_panel))?.port(), PANEL);
    let error = found(with(vec![other])).err().ok_or("no TM-D750")?;
    assert!(matches!(error, FindError::NoRadio), "{error}");
    let second = port("/dev/cu.usbmodem201", false);
    let error = found(with(vec![main(), panel(), second])).err();
    let error = error.ok_or("two main units")?;
    assert_eq!(
        error.to_string(),
        "more than one TM-D750 was found, at /dev/cu.usbmodem101, /dev/cu.usbmodem201; \
         name one with TmD750::at"
    );
    let named = TmD750::at_with(with(both.clone()), PANEL)?;
    assert_eq!(named.port(), PANEL);
    for wrong in ["/dev/cu.usbmodem1101", "/dev/cu.nothing"] {
        for (ports, found) in [
            (both.clone(), format!("; one is at {PANEL} and {MAIN_UNIT}")),
            (vec![main()], format!("; one is at {MAIN_UNIT}")),
            (vec![], ", and no TM-D750 was found on USB".to_owned()),
        ] {
            let error = TmD750::at_with(with(ports), wrong).err();
            let error = error.ok_or("no port of a TM-D750")?;
            assert_eq!(
                error.to_string(),
                format!("{wrong} is no USB port of a TM-D750{found}")
            );
        }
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
const _: fn(TmD750) = |mut radio| {
    let _task = tokio::spawn(async move {
        let _connection = radio.connect().await?;
        let _settings = radio.read_settings().await?;
        let _value = radio.read_setting(Setting::Beep).await?;
        let _status = radio.read_status().await?;
        let _event = radio.watch().await?.next().await;
        let _position = radio.read_position().await?;
        let mut kiss = radio.enter_kiss(Band::A).await?;
        let _received = kiss.receive().await;
        let _connection = kiss.exit().await;
        let _report = radio.change_settings("a.d750", []).await?;
        let _configuration = radio.back_up("b.d750").await?;
        let _report = radio.restore("c.d750", "b.d750").await?;
        let _modem = radio.start_terminal("d.d750").await?;
        let _held = radio.reset("e.d750", ResetKind::Vfo).await?;
        Ok::<(), TmD750Error>(())
    });
};
