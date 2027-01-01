//! A display of the progress that panics or takes long.

use std::mem::discriminant;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::dstar_data::set_to_dv;
use super::wlan::reached;
use super::*;
use crate::radio::readiness::READINESS_BUDGET;
use crate::tm_d750::simulator::Machine;
use crate::types::Region;

/// The calls that run a program, and then put the settings back.
#[derive(Debug, Clone, Copy)]
pub(super) enum Run {
    Terminal,
    DstarData,
}

impl Run {
    /// Run a program that only says that it `has_begun`.
    pub(super) async fn start(
        self,
        radio: &mut TmD750<Computer>,
        backup: PathBuf,
        has_begun: impl Fn() + Send + Sync,
    ) -> Result<(), RunError> {
        match self {
            Self::Terminal => {
                let run = radio.run_terminal(backup, async |_terminal| {
                    has_begun();
                    Ok(())
                });
                run.await
            }
            Self::DstarData => {
                let run = radio.run_dstar_data(backup, async |_data| {
                    has_begun();
                    Ok(())
                });
                run.await
            }
        }
    }
}

/// The radio at the port `name` of a computer that has both, with band A in DV.
fn ready_at(name: &str) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let radio = TmD750::at_with(both()?, name)?;
    set_to_dv(&radio);
    Ok(radio)
}

/// Fail like a display that has lost its terminal: at the step with the number
/// `first`, counted from 0, and at every later one.
fn fail_from(radio: &mut TmD750<Computer>, first: usize) {
    let mut seen = 0;
    radio.on_progress(move |_step| {
        seen += 1;
        if seen > first {
            resume_unwind(Box::new("a bug"));
        }
    });
}

/// The numbers of the steps that are of another kind than the one before.
fn turns(steps: &[SessionStep]) -> Vec<usize> {
    let mut before = None;
    let kinds = steps.iter().map(discriminant).enumerate();
    kinds
        .filter(|(_, kind)| before.replace(*kind) != Some(*kind))
        .map(|(number, _)| number)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn the_settings_are_back_wherever_the_display_panics() -> TestResult {
    let folder = Folder::new()?;
    for (run, port) in [(Run::Terminal, MAIN_UNIT), (Run::DstarData, PANEL)] {
        let mut radio = ready_at(port)?;
        let steps = watch(&mut radio);
        let begins_at = AtomicUsize::new(0);
        let has_begun = || {
            let seen = steps.lock().map_or(0, |steps| steps.len());
            begins_at.store(seen, Ordering::Relaxed);
        };
        let backup = folder.file(&format!("{run:?}.d750"));
        run.start(&mut radio, backup, has_begun).await?;
        let begins_at = begins_at.into_inner();
        let turns = turns(&taken(&steps));
        let [before, after] = [true, false].map(|is_before| {
            let turns = turns.iter();
            let turns = turns.filter(|&&turn| (turn < begins_at) == is_before);
            turns.count()
        });
        assert!(before > 3 && after > 3, "{run:?}: {turns:?}");

        for turn in turns {
            let backup = folder.file(&format!("{run:?}{turn}.d750"));
            let mut radio = ready_at(port)?;
            let original = memory(&radio);
            let computer = radio.host().clone();
            fail_from(&mut radio, turn);
            let runs = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&runs);
            let has_begun = move || {
                let _before = count.fetch_add(1, Ordering::Relaxed);
            };
            let task = tokio::spawn(async move { run.start(&mut radio, backup, has_begun).await });
            let ended = task.await;
            let machine = computer.machine();
            assert!(
                machine.memory == original,
                "{run:?}, step {turn}: every byte is back"
            );
            assert_eq!(machine.opens, machine.closes, "{run:?}, step {turn}");
            let panic = ended.err().ok_or("the call has to panic")?.into_panic();
            assert_eq!(panic.downcast_ref(), Some(&"a bug"), "{run:?}, step {turn}");
            assert_eq!(
                runs.load(Ordering::Relaxed),
                usize::from(turn >= begins_at),
                "{run:?}, step {turn}: the program does not begin after a panic"
            );
        }
    }
    Ok(())
}

/// What a slow display has shown, or what has gone wrong meanwhile.
type Shown = Result<Vec<SessionStep>, &'static str>;

/// Show the steps of the first session only when that has ended.
fn show_slowly(radio: &mut TmD750<Computer>) -> Arc<Mutex<Shown>> {
    const LIMIT: Duration = Duration::from_secs(2);
    let shown = Arc::new(Mutex::new(Shown::Ok(Vec::new())));
    let kept = Arc::clone(&shown);
    let computer = radio.host().clone();
    let begun_sessions = move |machine: &Machine| {
        let lines = machine.heard.iter();
        lines.filter(|line| *line == "0M PROGRAM").count()
    };
    let mut fault = None;
    radio.on_progress(move |step| {
        let begun = std::time::Instant::now();
        while step != SessionStep::Settling && fault.is_none() && computer.machine().starts == 0 {
            if begun.elapsed() > LIMIT {
                fault = Some("the session waits for the display");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        if step == SessionStep::TurningWlanOff {
            std::thread::sleep(Duration::from_millis(20));
            if begun_sessions(&computer.machine()) > 1 {
                fault = Some("the next session does not wait for the display");
            }
        }
        if let Ok(mut shown) = kept.lock() {
            match (&mut *shown, fault) {
                (shown, Some(fault)) => *shown = Err(fault),
                (Ok(steps), None) => steps.push(step),
                (Err(_), None) => {}
            }
        }
    });
    shown
}

/// The panel can crash in a session that has begun with WLAN on, and at the
/// port of the main unit it must not be missed for long.
#[tokio::test(start_paused = true)]
async fn no_session_with_wlan_on_waits_for_the_display() -> TestResult {
    let was_on = [Profile::PmOff, Profile::Pm3];
    let settings = steps(Settings::pages().len(), false, 0);
    let first = [SessionStep::TurningWlanOff, SessionStep::Restarting];
    let one_page = Region::new(0x5_0500, 0x5_0600)?;
    for interface in [Interface::PanelUsb, Interface::MainUnitUsb] {
        let mut radio = reached(interface, &was_on)?;
        let shown = show_slowly(&mut radio);
        let _settings = radio.read_settings().await?;
        let mut expected = settings.clone();
        if interface == Interface::PanelUsb {
            let _none = expected.splice(0..0, first);
        }
        assert_eq!(
            shown_since(&shown),
            Ok(expected),
            "{interface:?}: a long one"
        );

        let mut radio = reached(interface, &was_on)?;
        let shown = show_slowly(&mut radio);
        let _page = radio.read_memory(&[one_page]).await?;
        let expected = steps(1, false, 0);
        assert_eq!(
            shown_since(&shown),
            Ok(expected),
            "{interface:?}: a short one"
        );

        let mut radio = reached(interface, &was_on)?;
        let shown = show_slowly(&mut radio);
        assert_eq!(radio.turn_wlan_off().await?, was_on);
        let expected = [steps(WLAN_PAGES, false, 1), steps(WLAN_PAGES, false, 1)].concat();
        assert_eq!(
            shown_since(&shown),
            Ok(expected),
            "{interface:?}: WLAN itself"
        );
    }
    Ok(())
}

/// What a slow display has shown so far, without the wait for a steady port.
fn shown_since(shown: &Mutex<Shown>) -> Shown {
    let mut steps = shown
        .lock()
        .map_or(Err("it has panicked"), |shown| shown.clone())?;
    steps.retain(|step| *step != SessionStep::Settling);
    Ok(steps)
}

/// Not even the steps with which a call puts the settings back. The next call
/// shows its own.
#[test]
fn a_display_that_has_panicked_is_shown_nothing_more() -> TestResult {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()?;
    let folder = Folder::new()?;
    let mut radio = ready_at(MAIN_UNIT)?;
    let shown = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&shown);
    radio.on_progress(move |step| {
        if let Ok(mut steps) = kept.lock() {
            steps.push(step);
        }
        if step == SessionStep::Restarting {
            resume_unwind(Box::new("a bug"));
        }
    });
    for name in ["first.d750", "second.d750"] {
        let run = Run::Terminal.start(&mut radio, folder.file(name), || {});
        let ended = catch_unwind(AssertUnwindSafe(|| runtime.block_on(run)));
        assert!(ended.is_err(), "{name}: {ended:?}");
        let steps = taken(&shown);
        let first = steps
            .iter()
            .position(|step| *step == SessionStep::Restarting);
        assert_eq!(first.map(|first| first + 1), Some(steps.len()), "{name}");
    }
    Ok(())
}

/// The radio does not answer as a modem, which can take a minute to find out.
#[tokio::test(start_paused = true)]
async fn a_panic_ends_the_wait_for_the_modem() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = ready_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    set_fault(&radio, Fault::SilentModem);
    radio.on_progress(|step| {
        if step == SessionStep::Restarting {
            resume_unwind(Box::new("a bug"));
        }
    });
    let backup = folder.file("before.d750");
    let task = tokio::spawn(async move { Run::Terminal.start(&mut radio, backup, || {}).await });
    let panic = task.await.err().ok_or("the call has to panic")?;
    assert_eq!(panic.into_panic().downcast_ref(), Some(&"a bug"));
    let time = computer.now();
    assert!(time < READINESS_BUDGET, "it took {time:?}");
    assert!(computer.machine().memory == original, "every byte is back");
    Ok(())
}

/// The message of the panic is printed already. The error says what to do.
#[tokio::test(start_paused = true)]
async fn settings_that_are_not_back_are_told_instead_of_a_panic() -> TestResult {
    let folder = Folder::new()?;
    for (run, port) in [(Run::Terminal, MAIN_UNIT), (Run::DstarData, PANEL)] {
        // The first session has written then, and the second one is about to.
        for (number, step) in [(1, SessionStep::Restarting), (2, SessionStep::SavingBackup)] {
            let file = |name: &str| folder.file(&format!("{run:?}{number}{name}.d750"));
            let mut radio = ready_at(port)?;
            let original = memory(&radio);
            let computer = radio.host().clone();
            let mut seen = 0;
            radio.on_progress(move |now| {
                seen += usize::from(now == step);
                if seen == number {
                    let mut machine = computer.machine();
                    let fault = Fault::BreakAfterWrites(machine.writes());
                    machine.fault = Some(match step {
                        SessionStep::Restarting => Fault::PortStaysAway,
                        _ => fault,
                    });
                    drop(machine);
                    resume_unwind(Box::new("a bug"));
                }
            });
            let ended = run.start(&mut radio, file("before"), || {}).await;
            let RunError::NotPutBack {
                error,
                undo,
                before,
            } = error_of(ended)?
            else {
                return Err(format!("{run:?}, {step}").into());
            };
            let before = before.ok_or("the panic is missing")?;
            assert_eq!(before.to_string(), "the progress display panicked: a bug");
            assert_ne!(error.written(), Written::Everything, "{run:?}, {step}");

            // The port is back, and the program tries again.
            radio.host().machine().fault = None;
            let _steps = watch(&mut radio);
            let _report = radio.change_settings(file("again"), undo).await?;
            assert!(memory(&radio) == original, "{run:?}, {step}");
        }
    }
    Ok(())
}

/// The connection breaks while both roles are at the other band. The settings
/// are back, and then a connection of its own is for the roles.
#[tokio::test(start_paused = true)]
async fn the_control_band_is_back_when_the_display_panics() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = ready_at(PANEL)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let mut saved = 0;
    radio.on_progress(move |step| {
        saved += usize::from(step == SessionStep::SavingBackup);
        // The second session has ended then.
        if saved == 2 && step == SessionStep::Restarting {
            resume_unwind(Box::new("a bug"));
        }
    });
    let backup = folder.file("before.d750");
    let task = tokio::spawn(async move {
        let computer = radio.host().clone();
        let run = radio.run_dstar_data(backup, async |data| {
            computer.machine().fault = Some(Fault::BreakOnCommand("BC 1,1"));
            let sent = data.send(Band::A, b"Hello").await;
            assert!(sent.is_err(), "{sent:?}");
            Ok(())
        });
        run.await
    });
    let panic = task.await.err().ok_or("the call has to panic")?;
    assert_eq!(panic.into_panic().downcast_ref(), Some(&"a bug"));
    assert!(computer.machine().memory == original, "every byte is back");
    Ok(())
}
