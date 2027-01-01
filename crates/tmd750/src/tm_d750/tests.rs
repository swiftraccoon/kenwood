use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use super::simulator::{Computer, Fault, MASS_STORAGE, PAIRED, port, steps};
use super::*;
use crate::error::Error;
use crate::memory::Configuration;
use crate::radio::Progress;
use crate::settings::fixture::{factory, stored};
use crate::settings::{Change, Menu, PlanError, Setting, Settings};
use crate::transport::{Interface, SerialCandidate, UsbRole};
use crate::types::{Band, Page, Profile, ResetKind};

mod backup;
mod bluetooth;
mod cut_off;
mod display;
mod dstar_data;
mod ending;
mod failures;
mod find;
mod kiss;
mod memory;
mod ports;
mod ready;
mod reset;
mod settings;
mod startup_picture;
mod status;
mod terminal;
mod wlan;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The pages of a complete backup.
const EVERYTHING: usize = 1138;

/// The pages that a long session reads first, to see whether WLAN is on.
const WLAN_PAGES: usize = 8;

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

/// Send a message when a call comes to `step`.
fn at_step<H: ControlHost>(radio: &mut TmD750<H>, step: SessionStep) -> oneshot::Receiver<()> {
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

/// The connections that were opened (`+`) and closed (`-`) so far.
fn connections(radio: &TmD750<Computer>) -> Vec<String> {
    let mut lines = heard(radio);
    lines.retain(|line| line.starts_with(['+', '-']));
    lines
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

/// How often the radio went into programming mode.
fn sessions(radio: &TmD750<Computer>) -> usize {
    let heard = heard(radio);
    heard.iter().filter(|line| *line == "0M PROGRAM").count()
}

/// The error of a call that has to fail.
fn failed<T>(result: Result<T, TmD750Error>) -> Result<TmD750Error, &'static str> {
    result.err().ok_or("the call has to fail")
}

/// The error of a run that has to fail.
fn error_of(result: Result<(), RunError>) -> Result<RunError, &'static str> {
    result.err().ok_or("the run has to fail")
}

/// Two settings on different pages, neither with a command.
fn two_pages() -> Result<[Change; 2], crate::settings::InvalidValue> {
    Ok([
        Setting::BeepVolume.to("Level 3")?,
        Setting::AprsStatusText1.to("Hello")?,
    ])
}

/// A plan can be made from settings that were read earlier and written in a
/// session of one's own. Its guarded pages keep it from a radio on which
/// another profile was selected since; the changed pages alone do not.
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
        let port = Endpoint::from(port(MAIN_UNIT, false));
        let mut radio = Radio::new(computer.open(&port, DEFAULT_BAUD).await?);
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

#[tokio::test]
async fn a_call_runs_in_a_task_of_its_own() -> TestResult {
    let mut radio = fresh()?;
    let task = tokio::spawn(async move { radio.read_setting(Setting::VoxGain).await });
    assert_eq!(task.await??, "4");
    Ok(())
}

/// The future of a call is part of that of its caller, which Clippy finds too
/// large from 16 KiB.
#[test]
fn the_future_of_a_call_is_small() {
    fn size<'radio, F: Future>(_call: impl FnOnce(&'radio mut TmD750) -> F) -> usize {
        size_of::<F>()
    }

    for (call, size) in [
        ("wait", size(|radio| radio.wait_until_ready(Duration::ZERO))),
        ("connect", size(TmD750::connect)),
        ("read settings", size(TmD750::read_settings)),
        ("read one", size(|radio| radio.read_setting(Setting::Beep))),
        ("read status", size(TmD750::read_status)),
        ("watch", size(TmD750::watch)),
        ("read position", size(TmD750::read_position)),
        ("KISS", size(|radio| radio.enter_kiss(Band::A))),
        ("change", size(|radio| radio.change_settings("a", []))),
        ("read memory", size(|radio| radio.read_memory(&[]))),
        (
            "change memory",
            size(|radio| radio.change_memory("a", |_memory| Ok(()))),
        ),
        ("back up", size(|radio| radio.back_up("a"))),
        ("restore", size(|radio| radio.restore("a", "b"))),
        ("read picture", size(TmD750::read_startup_picture)),
        ("reset", size(|radio| radio.reset("a", ResetKind::Vfo))),
        ("WLAN off", size(TmD750::turn_wlan_off)),
        ("WLAN on", size(|radio| radio.turn_wlan_on(&[]))),
        ("terminal", size(|radio| radio.start_terminal("a"))),
        (
            "terminal program",
            size(|radio| radio.run_terminal("a", async |_terminal| Ok(()))),
        ),
        (
            "data program",
            size(|radio| radio.run_dstar_data("a", async |_data| Ok(()))),
        ),
    ] {
        assert!(size <= 8 * 1024, "{call}: {size} bytes");
    }
}

/// Every call on a real port can move between threads. This only has to
/// compile.
const _: fn(TmD750) = |mut radio| {
    let _task = tokio::spawn(async move {
        let _identity = radio.wait_until_ready(Duration::ZERO).await?;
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
        let profiles = radio.turn_wlan_off().await?;
        let _changed = radio.turn_wlan_on(&profiles).await?;
        let run = radio.run_terminal("f.d750", async |terminal| {
            let _status = terminal.radio.read_status().await?;
            Ok(())
        });
        let _ended: Result<(), RunError> = run.await;
        let run = radio.run_dstar_data("g.d750", async |data| {
            let _bands = data.radio().get_band_control().await?;
            let received = data.receive().await?;
            data.send(Band::A, &received).await?;
            Ok(())
        });
        let _ended: Result<(), RunError> = run.await;
        Ok::<(), TmD750Error>(())
    });
};

/// To find the paired radio is one, too.
#[cfg(feature = "bluetooth")]
const _: fn() = || {
    let _task = tokio::spawn(TmD750::bluetooth());
};
