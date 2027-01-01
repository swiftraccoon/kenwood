//! WLAN, turned off and on by two calls of its own, and by a long call for its
//! session.

use std::future::pending;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use tokio::task::yield_now;

use super::*;
use crate::memory::MemoryPart;
use crate::protocol::mcp::regions;
use crate::radio::backup::McpBackupOutcome;
use crate::radio::session::{Access, Further, Request, Writes};
use crate::settings::{InvalidValue, SettingsError};
use crate::tm_d750::session::Planned;
use crate::types::{Address, Region};

/// Where the radio has the number of the profile in use.
const PROFILE_IN_USE: usize = 0x4_F009;

/// The ways to the radio on which a crash of the panel cuts a session off.
const THROUGH_THE_PANEL: [Interface; 2] = [Interface::PanelUsb, Interface::Bluetooth];

/// The changes that turn WLAN on in `profiles`.
fn on(profiles: &[Profile]) -> Result<Vec<Change>, InvalidValue> {
    let on = |profile: &Profile| Ok(Setting::Wlan.to("On")?.in_profile(*profile));
    profiles.iter().map(on).collect()
}

/// A new radio with WLAN on in `profiles`.
fn with_wlan(profiles: &[Profile]) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let memory = stored(factory()?.configuration(), &on(profiles)?)?;
    Ok(found(Computer::with(&Settings::new(memory)?))?)
}

/// A new radio with WLAN on in `profiles`, and Bluetooth in the one in use.
/// Both of its ports are connected, and its calls use `interface`.
pub(super) fn reached(
    interface: Interface,
    profiles: &[Profile],
) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let mut changes = on(profiles)?;
    changes.push(Setting::Bluetooth.to("On")?);
    let memory = stored(factory()?.configuration(), &changes)?;
    let mut computer = Computer::with(&Settings::new(memory)?);
    computer.ports.push(port(PANEL, true));
    let endpoint = match interface {
        Interface::MainUnitUsb => port(MAIN_UNIT, false).into(),
        Interface::PanelUsb => port(PANEL, true).into(),
        Interface::Bluetooth => Endpoint::Bluetooth {
            address: PAIRED.parse()?,
            channel: None,
        },
    };
    Ok(TmD750::with_host(computer, endpoint))
}

#[tokio::test]
async fn wlan_goes_off_in_every_profile_and_on_again() -> TestResult {
    let was_on = [Profile::PmOff, Profile::Pm3];
    let mut radio = with_wlan(&was_on)?;
    let before = memory(&radio);
    let steps_seen = watch(&mut radio);
    assert_eq!(radio.turn_wlan_off().await?, was_on);
    let session = steps(WLAN_PAGES, false, 1);
    assert_eq!(
        taken(&steps_seen),
        [session.as_slice(), &session].concat(),
        "two short sessions"
    );
    let after = memory(&radio);
    let changed = before.iter().zip(&after).filter(|(old, new)| old != new);
    assert_eq!(changed.count(), 2, "nothing else is written");
    let settings = radio.read_settings().await?;
    for profile in Profile::ALL {
        assert_eq!(settings.get_in(Setting::Wlan, profile), "Off", "{profile}");
    }
    let _steps = taken(&steps_seen);

    assert_eq!(radio.turn_wlan_off().await?, [], "it was off everywhere");
    assert_eq!(taken(&steps_seen), steps(WLAN_PAGES, false, 0));
    assert_eq!(radio.turn_wlan_on(&was_on).await?, was_on);
    assert!(memory(&radio) == before, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn wlan_goes_on_in_the_profiles_that_are_named() -> TestResult {
    let mut radio = with_wlan(&[Profile::Pm1])?;
    let before = memory(&radio);
    assert_eq!(radio.turn_wlan_on(&[]).await?, []);
    assert_eq!(opens_and_closes(&radio), (0, 0), "there is nothing to do");

    let named = [Profile::Pm5, Profile::Pm1, Profile::Pm2, Profile::Pm5];
    let changed = radio.turn_wlan_on(&named).await?;
    assert_eq!(changed, [Profile::Pm2, Profile::Pm5], "it was on in PM1");
    let settings = radio.read_settings().await?;
    for profile in Profile::ALL {
        let is_on = settings.get_in(Setting::Wlan, profile).is_on();
        assert_eq!(is_on, named.contains(&profile), "{profile}");
    }
    assert!(memory(&radio) != before, "it was written");
    Ok(())
}

/// The settings that `error` names as in doubt.
fn in_doubt(error: &TmD750Error) -> Vec<String> {
    error.uncertain().iter().map(ToString::to_string).collect()
}

#[tokio::test]
async fn a_break_says_what_is_in_doubt_and_how_to_go_back() -> TestResult {
    let was_on = [Profile::PmOff, Profile::Pm3];
    let mut radio = with_wlan(&was_on)?;
    set_fault(&radio, Fault::BreakAfterWrites(1));
    let error = failed(radio.turn_wlan_off().await)?;
    assert_eq!(error.written(), Written::Partly);
    assert_eq!(in_doubt(&error), ["Menu 710 WLAN in PM3: On -> Off"]);
    assert_eq!(error.undo(), on(&was_on)?);
    assert_eq!(error.backup_file(), None);
    assert_eq!(
        error.to_string(),
        "the connection to the radio broke before it confirmed the last change; \
         Menu 710 WLAN in PM3 holds its old or its new value; \
         WLAN is off in PM Off now (Menu 710 turns it on); \
         turn the radio off and on, then read the settings"
    );

    let mut radio = with_wlan(&[])?;
    set_fault(&radio, Fault::BreakAfterWrites(0));
    let error = failed(radio.turn_wlan_on(&was_on).await)?;
    assert_eq!(error.written(), Written::Partly);
    assert_eq!(in_doubt(&error), ["Menu 710 WLAN in PM Off: Off -> On"]);
    Ok(())
}

/// Between the two sessions the radio does not come back, or its port does not
/// open any more.
#[tokio::test(start_paused = true)]
async fn an_error_between_two_sessions_says_that_one_is_missing() -> TestResult {
    for (number, step, fault, text) in [
        (
            1,
            SessionStep::Restarting,
            Fault::PortStaysAway,
            "the port of the radio has not come back after its restart; \
             some of the changes were made; \
             check the cable, or turn the radio off and on",
        ),
        (
            2,
            SessionStep::Settling,
            Fault::PortBusy(Interface::PanelUsb),
            "/dev/cu.usbmodem0x001 is in use by another program, \
             or by a connection that is still open here; \
             nothing was changed, but WLAN is off in PM Off now (Menu 710 turns it on); \
             close it and try again",
        ),
    ] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff, Profile::Pm3])?;
        let computer = radio.host().clone();
        let mut seen = 0;
        radio.on_progress(move |now| {
            seen += usize::from(now == step);
            if seen == number {
                computer.machine().fault = Some(fault);
            }
        });
        let error = failed(radio.turn_wlan_off().await)?;
        assert_eq!(error.to_string(), text);
        assert_eq!(error.written(), Written::Partly, "{step}");
        assert_eq!(error.undo(), on(&[Profile::PmOff])?, "{step}");
    }
    Ok(())
}

/// It has begun to write, so it finishes, and the stop is for the next call.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_leave_wlan_off_in_one_profile_alone() -> TestResult {
    let was_on = [Profile::PmOff, Profile::Pm3];
    let mut radio = reached(Interface::PanelUsb, &was_on)?;
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            stop.stop();
        }
    });
    assert_eq!(radio.turn_wlan_off().await?, was_on);
    let error = failed(radio.read_status().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    Ok(())
}

#[tokio::test]
async fn an_unknown_memory_is_left_alone() -> TestResult {
    let mut radio = with_wlan(&Profile::ALL)?;
    if let Some(format) = radio.host().machine().memory.get_mut(10) {
        *format = 1;
    }
    let error = failed(radio.turn_wlan_off().await)?;
    let refused = SettingsError::MemoryFormat { stored: 1 };
    assert!(
        matches!(error.failure(), Failure::Settings(error) if error.to_string() == refused.to_string()),
        "{error}"
    );
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(radio.host().machine().writes(), 0);
    Ok(())
}

/// What the calls are protected from. The simulated radio does here what a real
/// one does: its panel crashes, and only the main unit goes on. When that has
/// missed the panel for too long, it does not start again. It waits without an
/// end for a picture, which the panel keeps.
#[tokio::test(start_paused = true)]
async fn a_program_can_lose_a_radio_with_wlan_on() -> TestResult {
    let page = Page::new(Address::new(0x5_0500)?, 256)?;
    let picture = Page::new(Address::new(0x6_0000)?, 256)?;
    for (interface, page, pages, is_read, starts_again) in [
        (Interface::PanelUsb, page, 200, false, false),
        (Interface::Bluetooth, page, 200, false, false),
        (Interface::MainUnitUsb, page, 200, true, true),
        (Interface::MainUnitUsb, page, 1_300, true, false),
        (Interface::MainUnitUsb, picture, 200, false, false),
    ] {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let mut connection = radio.connect().await?;
        let mut session = connection.enter_mcp().await?;
        let mut outcome = Ok(());
        for _number in 0..pages {
            if outcome.is_ok() {
                outcome = session.read_page(page).await.map(|_bytes| ());
            }
        }
        assert_eq!(outcome.is_ok(), is_read, "{interface:?}: {outcome:?}");
        let ended = session.exit().await;
        assert_eq!(ended.is_ok(), is_read, "{interface:?}: {ended:?}");
        let machine = radio.host().machine();
        assert_eq!(!machine.is_programmed(), starts_again, "{interface:?}");
    }
    Ok(())
}

/// The call reads the memory as it was, and leaves it so.
#[tokio::test(start_paused = true)]
async fn a_long_call_turns_wlan_off_for_its_session() -> TestResult {
    let was_on = [Profile::PmOff, Profile::Pm3];
    for interface in Interface::ALL {
        let mut radio = reached(interface, &was_on)?;
        let before = memory(&radio);
        let steps_seen = watch(&mut radio);
        let settings = radio.read_settings().await?;
        for profile in Profile::ALL {
            let is_on = settings.get_in(Setting::Wlan, profile).is_on();
            assert_eq!(is_on, was_on.contains(&profile), "{interface:?}: {profile}");
        }
        assert!(memory(&radio) == before, "{interface:?}");

        // Everything is read at the port of the main unit before that can matter.
        let is_exposed = interface != Interface::MainUnitUsb;
        let mut steps_seen = taken(&steps_seen);
        steps_seen.retain(|step| *step != SessionStep::Settling);
        let mut expected = steps(Settings::pages().len(), false, 0);
        if is_exposed {
            let first = [SessionStep::TurningWlanOff, SessionStep::Restarting];
            let _none = expected.splice(0..0, first);
        }
        assert_eq!(steps_seen, expected, "{interface:?}");
        assert_eq!(sessions(&radio), 1 + usize::from(is_exposed));
        let writes = radio.host().machine().writes();
        assert_eq!(writes, 2 * usize::from(is_exposed), "off and on again");
    }
    Ok(())
}

/// The main unit has to ask the panel for the pictures, so its own port is no
/// better for them.
#[tokio::test(start_paused = true)]
async fn a_picture_is_read_with_wlan_off_at_every_port() -> TestResult {
    let folder = Folder::new()?;
    let of_pm1 = MemoryPart::StartupPicture(Profile::Pm1);
    let address = regions::startup_picture(Profile::Pm3);
    for (number, interface) in Interface::ALL.into_iter().enumerate() {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let before = memory(&radio);
        let _in_use = radio.read_startup_picture().await?;
        assert_eq!(sessions(&radio), 2, "{interface:?}: the one in use");
        let _other = radio.read_startup_picture_in(Profile::Pm2).await?;
        assert_eq!(sessions(&radio), 4, "{interface:?}: a named one");
        let backup = folder.file(&format!("{number}.d750"));
        let _saved = radio.back_up_with(backup, &[of_pm1]).await?;
        assert_eq!(sessions(&radio), 6, "{interface:?}: one in a backup");
        let _read = radio.read_memory(&[address]).await?;
        assert_eq!(sessions(&radio), 8, "{interface:?}: one by its address");
        assert!(memory(&radio) == before, "{interface:?}: WLAN is on");
    }
    Ok(())
}

/// A session of one's own cannot turn WLAN off, so it reads nothing.
#[tokio::test(start_paused = true)]
async fn a_backup_of_ones_own_reads_no_picture_with_wlan_on() -> TestResult {
    let positions = MemoryPart::PositionMemory;
    let of_pm1 = MemoryPart::StartupPicture(Profile::Pm1);
    for (interface, parts, reads) in [
        (Interface::MainUnitUsb, &[positions][..], true),
        (Interface::MainUnitUsb, &[positions, of_pm1], false),
        (Interface::PanelUsb, &[], false),
    ] {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let mut connection = radio.connect().await?;
        let progress = |_done| async {};
        let backup =
            connection.backup_mcp_with_parts_until_exit(Some(interface), parts, || false, progress);
        let report = backup.await;
        let outcome = &report.outcome;
        assert_eq!(
            matches!(outcome, McpBackupOutcome::AwaitingCatVerification),
            reads,
            "{interface:?}, {parts:?}: {outcome:?}"
        );
        if !reads {
            let is_wlan = matches!(outcome, McpBackupOutcome::WlanOn(Profile::PmOff));
            assert!(is_wlan, "{interface:?}, {parts:?}: {outcome:?}");
        }
        assert_eq!(report.exit, SessionExit::Acknowledged, "{interface:?}");
    }
    Ok(())
}

/// So nothing that fails later leaves WLAN off.
#[tokio::test(start_paused = true)]
async fn wlan_is_on_again_before_the_work_begins() -> TestResult {
    let folder = Folder::new()?;
    for (number, interface) in Interface::ALL.into_iter().enumerate() {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let before = memory(&radio);
        let backup = folder.file(&format!("{number}.d750"));
        let report = radio.change_settings(&backup, two_pages()?).await?;
        assert_eq!(report.changed().len(), 2, "{report}");
        let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
        assert!(saved.get(Setting::Wlan).is_on(), "as the radio held it");

        // It looks where WLAN is on, compares that page, writes it and reads it back.
        let heard = heard(&radio);
        let second = heard.iter().rposition(|line| line == "0M PROGRAM");
        let work = heard.iter().skip(second.ok_or("no session")? + 1);
        let begins: String = work.filter_map(|line| line.chars().next()).collect();
        let on_again = format!("{}RWR", "R".repeat(WLAN_PAGES));
        assert!(begins.starts_with(&on_again), "{interface:?}: {begins}");

        let backup = folder.file(&format!("{number}-later.d750"));
        let _report = radio.change_settings(backup, report.undo()).await?;
        assert!(memory(&radio) == before, "{interface:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_can_change_wlan_itself() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    for (value, needed) in [("Off", 2), ("On", 1)] {
        let earlier = sessions(&radio);
        let change = Setting::Wlan.to(value)?;
        let backup = folder.file(&format!("{value}.d750"));
        let report = radio.change_settings(backup, [change]).await?;
        assert_eq!(report.changed().len(), 1, "{report}");
        assert_eq!(sessions(&radio) - earlier, needed, "{value}");
    }
    assert!(radio.read_settings().await?.get(Setting::Wlan).is_on());
    Ok(())
}

/// How many pages each session has exchanged so far.
fn exchanged(radio: &TmD750<Computer>) -> Vec<usize> {
    let heard = heard(radio);
    let sessions = heard.split(|line| line == "0M PROGRAM").skip(1);
    let frames = |lines: &[String]| {
        let frames = lines.iter();
        frames.filter(|line| line.starts_with(['R', 'W'])).count()
    };
    sessions.map(frames).collect()
}

/// The panel can crash some seconds after a session has begun with WLAN on in
/// the profile in use, which is PM Off here. So that one goes off by itself.
#[tokio::test(start_paused = true)]
async fn turning_wlan_off_is_over_before_the_panel_can_crash() -> TestResult {
    const CHANGED: usize = 3;
    for interface in Interface::ALL {
        for (was_on, expected) in [
            (&[][..], vec![0]),
            (&[Profile::PmOff], vec![1]),
            (&[Profile::Pm1, Profile::Pm3], vec![2]),
            (&[Profile::PmOff, Profile::Pm3], vec![1, 1]),
            (&Profile::ALL, vec![1, 5]),
        ] {
            let mut radio = reached(interface, was_on)?;
            let before = memory(&radio);
            assert_eq!(radio.turn_wlan_off().await?, was_on, "{interface:?}");
            let expected = expected.iter().map(|on| WLAN_PAGES + CHANGED * on);
            let expected: Vec<usize> = expected.collect();
            assert_eq!(exchanged(&radio), expected, "{interface:?}: {was_on:?}");
            assert_eq!(radio.turn_wlan_on(was_on).await?, was_on, "{interface:?}");
            assert!(memory(&radio) == before, "{interface:?}: {was_on:?}");
            let sessions_needed = expected.len() + usize::from(!was_on.is_empty());
            assert_eq!(sessions(&radio), sessions_needed, "{interface:?}");
        }
    }
    Ok(())
}

/// With WLAN on in the profile in use, turning it on in others is a long call
/// as any other one.
#[tokio::test(start_paused = true)]
async fn turning_wlan_on_is_protected_as_well() -> TestResult {
    for interface in Interface::ALL {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let changed = radio.turn_wlan_on(&Profile::ALL).await?;
        assert_eq!(changed.len(), 5, "{interface:?}: {changed:?}");
        let exchanged = exchanged(&radio);
        let first = exchanged.first().ok_or("no session")?;
        assert!(*first <= 12, "{interface:?}: {exchanged:?}");
        assert_eq!(exchanged.len(), 2, "{interface:?}: {exchanged:?}");
        assert_eq!(radio.turn_wlan_off().await?, Profile::ALL, "{interface:?}");
    }
    Ok(())
}

/// Up to twelve pages are exchanged with WLAN on. A page of a write counts four
/// times. That would be too many for the pages of a session that turns WLAN
/// off, but that one cannot wait until WLAN is off.
#[tokio::test(start_paused = true)]
async fn a_session_with_few_pages_leaves_wlan_on() -> TestResult {
    let one_more = |page: Page| Further {
        count: 1,
        within: page.region(),
        pages: Box::new(move |_read| vec![page]),
    };
    for (access, count, has_more, needed) in [
        (Access::Read, 12, false, 1),
        (Access::Read, 13, false, 2),
        (Access::Read, 12, true, 2),
        (Access::Write, 3, false, 1),
        (Access::Write, 4, false, 2),
        (Access::WlanOff, WLAN_PAGES, false, 1),
    ] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let (pages, others) = Settings::pages().split_at(count);
        let further = others.first().filter(|_| has_more);
        let request = Request {
            further: further.copied().map(one_more),
            ..Request::new(access, pages.to_vec())
        };
        let plan = |_identity: Identity, pages: Vec<(Page, Vec<u8>)>| {
            Ok((Writes::default(), Planned::reading(pages.len())))
        };
        let (read, _no_backup) = radio.session(request, plan).await?;
        assert_eq!(read, count + usize::from(has_more), "{access:?}");
        assert_eq!(sessions(&radio), needed, "{access:?}: {read} pages");
    }
    Ok(())
}

/// Where a call is told to stop, and how many sessions it has had when it ends.
#[tokio::test(start_paused = true)]
async fn a_stopped_call_leaves_wlan_on() -> TestResult {
    let reading = SessionStep::Reading(Progress {
        done: 3,
        total: Settings::pages().len(),
    });
    for (step, needed) in [(SessionStep::Restarting, 2), (reading, 2)] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        let stop = radio.stop_handle();
        radio.on_progress(move |now| {
            if now == step {
                stop.stop();
            }
        });
        let error = failed(radio.read_settings().await)?;
        assert!(
            matches!(error.failure(), Failure::Stopped),
            "{step}: {error}"
        );
        assert_eq!(error.written(), Written::Nothing, "{step}");
        assert_eq!(error.undo(), [], "{step}");
        assert_eq!(sessions(&radio), needed, "{step}");
        assert!(memory(&radio) == before, "{step}");
    }
    Ok(())
}

/// The stop comes when the session has just begun, or when WLAN has just gone
/// off. Then it waits until WLAN is on again.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_leave_wlan_off() -> TestResult {
    for (writes, needed) in [(0, 1), (1, 2)] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        let (stop, computer) = (radio.stop_handle(), radio.host().clone());
        let has_come_so_far = || {
            let machine = computer.machine();
            machine.is_programmed() && machine.writes() >= writes
        };
        let stopping = async {
            while !has_come_so_far() {
                yield_now().await;
            }
            stop.stop();
            pending().await
        };
        let result = tokio::select! {
            biased;
            never = stopping => never,
            result = radio.read_settings() => result,
        };
        let error = failed(result)?;
        assert!(matches!(error.failure(), Failure::Stopped), "{error}");
        assert_eq!(error.undo(), [], "{error}");
        assert_eq!(sessions(&radio), needed, "{writes} writes");
        assert!(memory(&radio) == before, "{writes} writes: WLAN is on");
    }
    Ok(())
}

/// Nobody knows then whether the radio is still in programming mode, or whether
/// the port is free. So no other session follows.
#[tokio::test(start_paused = true)]
async fn an_uncertain_end_leaves_wlan_off() -> TestResult {
    for fault in [Fault::ExitUnanswered, Fault::HostFails] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        set_fault(&radio, fault);
        let computer = radio.host().clone();
        radio.on_progress(move |step| {
            if step == SessionStep::Restarting {
                // Another session would succeed.
                computer.machine().fault = None;
            }
        });
        let error = failed(radio.read_settings().await)?;
        assert_eq!(sessions(&radio), 1, "{fault:?}: {error}");
        assert_eq!(error.undo(), on(&[Profile::PmOff])?, "{fault:?}: {error}");
        assert!(error.to_string().contains("WLAN is off in PM Off now"));
    }
    Ok(())
}

/// The call ends the session at the port of the main unit then, or finds out
/// that the radio starts again, and goes on.
#[tokio::test(start_paused = true)]
async fn a_break_at_the_end_does_not_leave_wlan_off() -> TestResult {
    for fault in [Fault::BreakOnExit, Fault::ExitLost, Fault::ExitUnconfirmed] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        set_fault(&radio, fault);
        let settings = radio.read_settings().await?;
        assert!(settings.get(Setting::Wlan).is_on(), "{fault:?}");
        assert_eq!(sessions(&radio), 2, "{fault:?}");
        assert!(memory(&radio) == before, "{fault:?}");
    }
    Ok(())
}

/// Change the memory at the radio while it starts again with WLAN off.
fn change_meanwhile(
    radio: &mut TmD750<Computer>,
    change: impl FnOnce(&mut Vec<u8>) + Send + 'static,
) {
    let computer = radio.host().clone();
    let mut change = Some(change);
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting
            && let Some(change) = change.take()
        {
            change(&mut computer.machine().memory);
        }
    });
}

#[tokio::test(start_paused = true)]
async fn wlan_goes_off_once_more_if_somebody_turns_it_on() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    let before = memory(&radio);
    let on_again = before.clone();
    change_meanwhile(&mut radio, |memory| *memory = on_again);
    let settings = radio.read_settings().await?;
    assert!(settings.get(Setting::Wlan).is_on());
    assert_eq!(sessions(&radio), 3);
    assert!(memory(&radio) == before, "WLAN is on");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wlan_goes_off_in_a_profile_that_somebody_selects() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff, Profile::Pm3])?;
    let mut expected = memory(&radio);
    let select = |memory: &mut Vec<u8>| {
        if let Some(profile) = memory.get_mut(PROFILE_IN_USE) {
            *profile = Profile::Pm3.index();
        }
    };
    select(&mut expected);
    change_meanwhile(&mut radio, select);
    let settings = radio.read_settings().await?;
    assert_eq!(settings.active_profile(), Profile::Pm3);
    assert_eq!(sessions(&radio), 3);
    assert!(memory(&radio) == expected, "it is on in both");
    Ok(())
}

/// WLAN goes on at the next five starts of this radio. The call takes the risk
/// before that, and the panel crashes.
#[tokio::test(start_paused = true)]
async fn a_radio_does_not_start_again_for_ever() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    let before = memory(&radio);
    let computer = radio.host().clone();
    let mut starts = 0;
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting && starts < 5 {
            starts += 1;
            computer.machine().memory.clone_from(&before);
        }
    });
    let error = failed(radio.read_settings().await)?;
    assert_eq!(error.undo(), [], "{error}");
    assert_eq!(sessions(&radio), 3, "{error}");
    Ok(())
}

/// Begin to read the settings, and drop the call when the radio starts again
/// with WLAN off.
async fn drop_between_the_sessions(radio: &mut TmD750<Computer>) -> TestResult {
    let reached = at_step(radio, SessionStep::Restarting);
    tokio::select! {
        biased;
        message = reached => Ok(message?),
        result = radio.read_settings() => {
            let result = result.map(|_settings| ());
            Err(format!("it ended before: {result:?}").into())
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_next_session_turns_wlan_on_after_a_dropped_call() -> TestResult {
    for interface in THROUGH_THE_PANEL {
        let mut radio = reached(interface, &[Profile::PmOff])?;
        let before = memory(&radio);
        drop_between_the_sessions(&mut radio).await?;
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
        assert!(memory(&radio) != before, "a command does not do that");

        let settings = radio.read_settings().await?;
        assert!(settings.get(Setting::Wlan).is_on(), "{interface:?}");
        assert!(memory(&radio) == before, "{interface:?}");
        assert_eq!(sessions(&radio), 2, "{interface:?}: none more for that");
    }
    Ok(())
}

/// After a dropped call, another radio is connected to the same port. Its owner
/// has turned WLAN off.
#[tokio::test(start_paused = true)]
async fn wlan_stays_off_in_a_radio_that_takes_the_place() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    let _answered = radio.read_setting(Setting::VoxGain).await?;
    drop_between_the_sessions(&mut radio).await?;
    radio.host().machine().panel_serial = "B7654321";
    let before = memory(&radio);

    let settings = radio.read_settings().await?;
    assert!(!settings.get(Setting::Wlan).is_on());
    assert!(memory(&radio) == before, "nothing is written to it");
    assert_eq!(sessions(&radio), 2);
    Ok(())
}

/// Before the next call, somebody selects another profile at the radio.
#[tokio::test(start_paused = true)]
async fn wlan_goes_on_again_in_each_profile() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff, Profile::Pm3])?;
    let mut expected = memory(&radio);
    drop_between_the_sessions(&mut radio).await?;
    for memory in [&mut expected, &mut radio.host().machine().memory] {
        let profile = memory.get_mut(PROFILE_IN_USE).ok_or("no profile")?;
        *profile = Profile::Pm3.index();
    }
    let settings = radio.read_settings().await?;
    assert_eq!(settings.active_profile(), Profile::Pm3);
    assert!(memory(&radio) == expected, "it is on in both");
    assert_eq!(sessions(&radio), 3, "WLAN was on in this one, too");
    Ok(())
}

/// The radio does not come back after WLAN was turned off, by the call itself
/// or by one that was dropped before it.
#[tokio::test(start_paused = true)]
async fn an_error_says_that_wlan_is_off() -> TestResult {
    for follows_a_dropped_call in [false, true] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        if follows_a_dropped_call {
            drop_between_the_sessions(&mut radio).await?;
        }
        let computer = radio.host().clone();
        radio.on_progress(move |step| {
            if step == SessionStep::Restarting {
                computer.machine().fault = Some(Fault::PortStaysAway);
            }
        });
        let error = failed(radio.read_settings().await)?;
        assert_eq!(
            error.to_string(),
            "the port of the radio has not come back after its restart; \
             nothing was changed, but WLAN is off in PM Off now (Menu 710 turns it on); \
             check the cable, or turn the radio off and on"
        );
        assert_eq!(error.written(), Written::Partly);
        assert_eq!(error.undo(), on(&[Profile::PmOff])?);

        radio.on_progress(|_step| {});
        radio.host().machine().fault = None;
        let _settings = radio.read_settings().await?;
        assert!(memory(&radio) == before, "the next call turns it on again");
    }
    Ok(())
}

/// Somebody has turned WLAN on at the radio since a call was dropped. The next
/// one turns it off for itself, and a stop does not leave it so.
#[tokio::test(start_paused = true)]
async fn a_call_after_a_dropped_one_is_not_stopped_between_its_sessions() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    let before = memory(&radio);
    drop_between_the_sessions(&mut radio).await?;
    radio.host().machine().memory.clone_from(&before);

    let stop = radio.stop_handle();
    let mut is_off = false;
    radio.on_progress(move |step| {
        is_off |= step == SessionStep::TurningWlanOff;
        if is_off && step == SessionStep::Restarting {
            stop.stop();
        }
    });
    let error = failed(radio.read_settings().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    assert_eq!(error.undo(), [], "{error}");
    assert_eq!(
        sessions(&radio),
        3,
        "one of the first call, two of this one"
    );
    assert!(memory(&radio) == before, "WLAN is on");
    Ok(())
}

/// Nobody knows where such a memory has WLAN. A call that could do its work all
/// the same fails, so that it does not hide that. Nor does a display that
/// panics whenever the radio starts again.
#[tokio::test(start_paused = true)]
async fn a_memory_in_which_wlan_cannot_go_on_again_is_an_error() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    drop_between_the_sessions(&mut radio).await?;
    let writes = radio.host().machine().writes();
    *radio
        .host()
        .machine()
        .memory
        .get_mut(10)
        .ok_or("no byte 10")? = 1;
    radio.on_progress(|now| {
        if now == SessionStep::Restarting {
            resume_unwind(Box::new("a bug"));
        }
    });

    let settings = Region::new(0x5_0500, 0x5_0600)?;
    let error = failed(radio.read_memory(&[settings]).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "{}; nothing was changed, but WLAN is off in PM Off now (Menu 710 turns it on)",
            SettingsError::MemoryFormat { stored: 1 }
        )
    );
    assert_eq!(error.undo(), on(&[Profile::PmOff])?);
    assert_eq!(radio.host().machine().writes(), writes);
    Ok(())
}

/// Fail like a display that has lost its terminal, at `step` of a call that has
/// turned WLAN off.
fn panic_at(radio: &mut TmD750<Computer>, step: SessionStep, fault: Option<Fault>) {
    let computer = radio.host().clone();
    let mut is_off = false;
    radio.on_progress(move |now| {
        is_off |= now == SessionStep::TurningWlanOff;
        if is_off && now == step {
            computer.machine().fault = fault;
            resume_unwind(Box::new("a bug"));
        }
    });
}

#[test]
fn a_display_that_panics_between_the_sessions_leaves_wlan_on() -> TestResult {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()?;
    for step in [SessionStep::Restarting, SessionStep::Settling] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        panic_at(&mut radio, step, None);
        let call = AssertUnwindSafe(|| runtime.block_on(radio.read_settings()));
        let panic = catch_unwind(call).err().ok_or("the call has to panic")?;
        assert_eq!(panic.downcast_ref(), Some(&"a bug"), "{step}");
        assert_eq!(sessions(&radio), 2, "{step}");
        assert!(memory(&radio) == before, "{step}");
    }

    // The error says more than the panic, whose message is printed already.
    for (fault, needed) in [(Fault::PortStaysAway, 1), (Fault::BreakAfterWrites(1), 2)] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        panic_at(&mut radio, SessionStep::Restarting, Some(fault));
        let error = failed(runtime.block_on(radio.read_settings()))?;
        assert_eq!(error.undo(), on(&[Profile::PmOff])?, "{error}");
        assert_eq!(sessions(&radio), needed, "{error}");
    }
    Ok(())
}

/// The connection breaks when WLAN is to be turned off, or on again.
#[tokio::test(start_paused = true)]
async fn a_break_leaves_wlan_in_doubt_until_the_next_call() -> TestResult {
    for (writes, change) in [(0, "On -> Off"), (1, "Off -> On")] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        let before = memory(&radio);
        set_fault(&radio, Fault::BreakAfterWrites(writes));
        let error = failed(radio.read_settings().await)?;
        assert_eq!(
            in_doubt(&error),
            [format!("Menu 710 WLAN in PM Off: {change}")]
        );
        assert_eq!(error.written(), Written::Partly, "{change}");
        assert_eq!(error.undo(), on(&[Profile::PmOff])?, "{change}");
        assert_eq!(
            error.to_string(),
            "the connection to the radio broke before it confirmed the last change; \
             Menu 710 WLAN in PM Off holds its old or its new value; \
             check the connection, then read the settings"
        );

        radio.host().machine().fault = None;
        let settings = radio.read_settings().await?;
        assert!(settings.get(Setting::Wlan).is_on(), "{change}");
        assert!(memory(&radio) == before, "{change}");
    }
    Ok(())
}

/// The page of WLAN is read to look for it, and again right before it is
/// written.
#[tokio::test(start_paused = true)]
async fn a_break_before_wlan_goes_off_leaves_it_on() -> TestResult {
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    let before = memory(&radio);
    set_fault(&radio, Fault::BreakOnRead(0x5_1400, 2));
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "the connection to the radio broke while its memory was read; nothing was changed; \
         check the connection, and try again"
    );
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(error.undo(), []);
    assert_eq!(in_doubt(&error), Vec::<String>::new());
    assert!(memory(&radio) == before, "nothing was written");
    Ok(())
}

/// WLAN has gone off and on by then, with an answer to each.
#[tokio::test(start_paused = true)]
async fn a_break_in_the_work_leaves_no_doubt_about_wlan() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
    set_fault(&radio, Fault::BreakAfterWrites(2));
    let change = Setting::BeepVolume.to("Level 3")?;
    let changes = radio.change_settings(folder.file("before.d750"), [change]);
    let error = failed(changes.await)?;
    assert_eq!(error.written(), Written::Partly);
    let undo: Vec<String> = error.undo().iter().map(Change::to_string).collect();
    assert_eq!(undo, ["Menu 921 Beep Volume in PM Off: Level 5"]);
    assert_eq!(
        in_doubt(&error),
        ["Menu 921 Beep Volume: Level 5 -> Level 3"]
    );
    Ok(())
}

/// The library does not write to such a firmware, and does not know where such
/// a memory has WLAN.
#[tokio::test(start_paused = true)]
async fn nothing_is_written_to_an_unknown_radio() -> TestResult {
    for is_firmware in [true, false] {
        let mut radio = reached(Interface::PanelUsb, &[Profile::PmOff])?;
        if is_firmware {
            radio.host().machine().firmware = "1.04";
        } else {
            *radio
                .host()
                .machine()
                .memory
                .get_mut(10)
                .ok_or("no byte 10")? = 1;
        }
        let error = failed(radio.read_settings().await)?;
        assert!(matches!(error.failure(), Failure::CutOff), "{error}");
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert_eq!(radio.host().machine().writes(), 0, "{error}");
    }
    Ok(())
}
