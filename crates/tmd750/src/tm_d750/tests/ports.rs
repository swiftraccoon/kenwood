//! The two USB ports of the radio, and the modes that take one.

use super::*;
use crate::radio::readiness::SETTLE_QUIET;
use crate::types::DvGatewayMode;

#[tokio::test(start_paused = true)]
async fn the_panel_has_to_be_steady_first() -> TestResult {
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port(PANEL, true)];
    let mut radio = found(computer)?;
    let steps_seen = watch(&mut radio);
    let _settings = radio.read_settings().await?;
    let steps = taken(&steps_seen);
    assert_eq!(steps.first(), Some(&SessionStep::Settling));
    assert!(
        radio.host().now() >= SETTLE_QUIET,
        "it waited before the session"
    );
    let after_session = radio.host().now();
    drop(radio.connect().await?);
    assert!(
        radio.host().now() >= after_session + SETTLE_QUIET,
        "the port goes away once more after a session"
    );
    let steady = radio.host().now();
    drop(radio.connect().await?);
    assert_eq!(radio.host().now(), steady, "it is steady now");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_other_port_is_held_while_the_memory_is_read() -> TestResult {
    let mut radio = found(both()?)?;
    let _settings = radio.read_settings().await?;
    let mut lines = heard(&radio);
    lines.retain(|line| line.starts_with(['+', '-', '0', 'E']));
    assert_eq!(
        lines,
        [
            "+ main unit",
            "+ panel",
            "0M PROGRAM",
            "E",
            "- main unit",
            "- panel",
            "+ main unit",
            "- main unit",
        ],
        "opened before the session and closed after it, and not for the check"
    );
    let _gain = radio.read_setting(Setting::VoxGain).await?;
    let (opens, _closes) = opens_and_closes(&radio);
    assert_eq!(opens, 4, "a command needs one port");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_session_at_the_panel_holds_the_port_of_the_main_unit() -> TestResult {
    let mut radio = TmD750::at_with(both()?, PANEL)?;
    let _settings = radio.read_settings().await?;
    let session = ["+ panel", "+ main unit", "- panel", "- main unit"];
    assert_eq!(
        connections(&radio).get(..4),
        Some(&session.map(String::from)[..])
    );
    Ok(())
}

/// Nothing tells to which radio the other port belongs.
#[tokio::test(start_paused = true)]
async fn the_port_of_another_radio_is_left_alone() -> TestResult {
    let mut computer = both()?;
    computer.ports.push(port("/dev/cu.usbmodem201", false));
    let mut radio = TmD750::at_with(computer, MAIN_UNIT)?;
    let _settings = radio.read_settings().await?;
    assert!(
        !connections(&radio).contains(&"+ panel".to_owned()),
        "there are two radios with a main unit"
    );
    Ok(())
}

/// The port of the main unit of a second radio.
const OTHER_MAIN_UNIT: &str = "/dev/cu.usbmodem201";

/// A second radio, connected by both of its ports, with VOX Gain 7.
fn another() -> Result<Computer, Box<dyn std::error::Error>> {
    let mut other = Computer::with(&factory()?);
    other.ports = vec![
        port(OTHER_MAIN_UNIT, false),
        port("/dev/cu.usbmodem0x002", true),
    ];
    let mut machine = other.machine();
    machine.panel_serial = "B7654321";
    let _before = machine.readings.insert("AE", "AE B7654321,K01");
    *machine.memory.get_mut(0x5_0516).ok_or("VOX Gain")? = 7;
    drop(machine);
    Ok(other)
}

/// A computer with two radios, each connected by both of its ports, and the
/// second radio alone.
fn two_radios() -> Result<(Computer, Computer), Box<dyn std::error::Error>> {
    let other = another()?;
    let mut computer = both()?;
    computer.others.push(other.clone());
    Ok((computer, other))
}

/// The ports of a radio are away while it starts, and those of the other one
/// are not.
#[tokio::test(start_paused = true)]
async fn no_other_radio_is_taken_for_one_that_starts_again() -> TestResult {
    let folder = Folder::new()?;
    for (number, path) in [MAIN_UNIT, PANEL].into_iter().enumerate() {
        let (computer, other) = two_radios()?;
        let mut radio = TmD750::at_with(computer, path)?;
        let _settings = radio.read_settings().await?;
        assert_eq!(radio.endpoint().name(), path, "after a reading");
        let file = folder.file(&format!("{number}.d750"));
        let _report = radio.change_settings(file, two_pages()?).await?;
        assert_eq!(radio.endpoint().name(), path, "after a change");

        drop(radio.connect().await?);
        radio.host().machine().restart();
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
        assert_eq!(radio.endpoint().name(), path, "after a start by hand");
        radio.host().machine().restart();
        let _identity = radio.wait_until_ready(Duration::from_secs(60)).await?;
        assert_eq!(radio.endpoint().name(), path, "after a wait for it");

        set_fault(&radio, Fault::ExitUnanswered);
        let _error = failed(radio.read_settings().await)?;
        radio.host().machine().fault = None;
        radio.host().machine().restart();
        assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
        assert_eq!(radio.endpoint().name(), path, "after a session went wrong");
        assert_eq!(other.machine().heard, Vec::<String>::new(), "{path}");
    }
    Ok(())
}

/// The radio is turned off before the first call, so its serial number is not
/// known.
#[tokio::test(start_paused = true)]
async fn no_other_radio_is_taken_for_one_that_has_not_answered_yet() -> TestResult {
    let (computer, other) = two_radios()?;
    let mut radio = TmD750::at_with(computer, PANEL)?;
    set_fault(&radio, Fault::PortStaysAway);
    radio.host().machine().restart();
    let folder = Folder::new()?;
    let changes = radio.change_settings(folder.file("a.d750"), two_pages()?);
    let error = failed(changes.await)?;
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert_eq!(other.machine().heard, Vec::<String>::new(), "{error}");
    Ok(())
}

/// Nobody knows yet that its port is one of another radio. Its answer shows it,
/// and the call goes on waiting.
#[tokio::test(start_paused = true)]
async fn a_radio_that_is_connected_meanwhile_is_not_taken_for_this_one() -> TestResult {
    let mut radio = TmD750::at_with(both()?, MAIN_UNIT)?;
    drop(radio.connect().await?);
    radio.host().machine().restart();
    let other = another()?;
    radio.host.others.push(other.clone());
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert_eq!(radio.endpoint().name(), MAIN_UNIT);
    let heard = other.machine().heard.clone();
    assert!(heard.contains(&"AE".to_owned()), "it was asked: {heard:?}");

    // It stays the wrong one when the right one does not come back.
    drop(radio.connect().await?);
    set_fault(&radio, Fault::PortStaysAway);
    radio.host().machine().restart();
    let folder = Folder::new()?;
    let changes = radio.change_settings(folder.file("a.d750"), two_pages()?);
    let error = failed(changes.await)?;
    assert_eq!(
        error.to_string(),
        "/dev/cu.usbmodem101 is not there; nothing was changed; \
         check the cable, and that the radio is on"
    );
    assert_eq!(other.machine().writes(), 0);
    Ok(())
}

/// As on Linux, when both have started at the same time.
#[tokio::test(start_paused = true)]
async fn two_radios_that_have_changed_places_are_told_apart() -> TestResult {
    let (computer, other) = two_radios()?;
    let mut radio = TmD750::at_with(computer, MAIN_UNIT)?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    radio.host.ports = vec![port(OTHER_MAIN_UNIT, false)];
    for neighbor in &mut radio.host.others {
        neighbor.ports = vec![port(MAIN_UNIT, false)];
    }
    for _ in 0..2 {
        let error = failed(radio.read_setting(Setting::VoxGain).await)?;
        assert_eq!(
            error.to_string(),
            "another TM-D750 than before answers at /dev/cu.usbmodem101; nothing was changed; \
             name the port of the radio with TmD750::at"
        );
    }
    assert!(!other.machine().heard.contains(&"0M PROGRAM".to_owned()));
    let mut radio = TmD750::at_with(radio.host().clone(), OTHER_MAIN_UNIT)?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// Somebody has connected another radio with the same cable.
#[tokio::test(start_paused = true)]
async fn the_only_radio_is_the_right_one() -> TestResult {
    let mut radio = fresh()?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let serial = "AE B7654321,K01";
    let _before = radio.host().machine().readings.insert("AE", serial);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let _settings = radio.read_settings().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_program_at_a_port_is_named() -> TestResult {
    let mut radio = found(both()?)?;
    set_fault(&radio, Fault::PortBusy(Interface::PanelUsb));
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "/dev/cu.usbmodem0x001, another USB port of the radio, is in use by another program, or \
         by a connection that is still open here; nothing was changed; close it and try again"
    );
    assert!(!was_programmed(&radio), "it is refused before that");
    assert_eq!(opens_and_closes(&radio), (1, 1));
    let gain = radio.read_setting(Setting::VoxGain).await?;
    assert_eq!(gain, "4", "a command needs one port");

    set_fault(&radio, Fault::PortBusy(Interface::MainUnitUsb));
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    let text = "/dev/cu.usbmodem101 is in use by another program, or by a connection that is \
                still open here; nothing was changed; close it and try again";
    assert_eq!(error.to_string(), text);
    assert_eq!(format!("{error:?}"), format!("TmD750Error({text:?})"));
    Ok(())
}

#[tokio::test]
async fn a_connection_that_is_still_open_is_in_the_way() -> TestResult {
    let mut radio = fresh()?;
    let connection = radio.connect().await?;
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::PortInUse { port } if port == MAIN_UNIT),
        "{error}"
    );
    assert_eq!(radio.host().now(), Duration::ZERO, "at once");
    drop(connection);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[tokio::test]
async fn a_port_that_the_user_may_not_open_is_an_error() -> TestResult {
    let mut radio = fresh()?;
    set_fault(&radio, Fault::PortForbidden);
    let error = failed(radio.read_settings().await)?;
    assert_eq!(
        error.to_string(),
        "/dev/cu.usbmodem101 was not opened: permission denied; nothing was changed; \
         allow this user to open it: on Linux, add the user to the group of the port, often \
         dialout, and log in again"
    );
    Ok(())
}

#[tokio::test]
async fn a_port_with_another_name_after_the_restart_is_kept() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().new_name = Some("/dev/ttyACM1");
    let _settings = radio.read_settings().await?;
    assert_eq!(radio.endpoint().name(), "/dev/ttyACM1");
    let _settings = radio.read_settings().await?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// Every mode of Menu 650 leaves a port that takes commands, as long as Menu
/// 986 names another one.
#[tokio::test(start_paused = true)]
async fn settings_are_written_in_every_gateway_mode() -> TestResult {
    let folder = Folder::new()?;
    for (number, mode) in ["Off", "Direct Mode", "Terminal Mode"].iter().enumerate() {
        let mut radio = found(both()?)?;
        radio.host().machine().set_gateway(u8::try_from(number)?);
        let original = memory(&radio);
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let report = radio
            .change_settings(file("a"), [Setting::BeepVolume.to("Level 3")?])
            .await?;
        assert_eq!(report.changed().len(), 1, "{mode}");
        for other in ["Off", "Direct Mode", "Terminal Mode"] {
            let change = Setting::DvGatewayMode.to(other)?.allow_disconnect();
            let changed = radio
                .change_settings(file(other), [change])
                .await
                .map_err(|error| format!("{mode} to {other}: {error}"))?;
            let now = radio.read_settings().await?;
            assert_eq!(now.get(Setting::DvGatewayMode), other, "from {mode}");
            let undo = changed.undo().into_iter().map(Change::allow_disconnect);
            let _undone = radio
                .change_settings(file(&format!("{other} back")), undo)
                .await?;
        }
        let _undone = radio.change_settings(file("z"), report.undo()).await?;
        assert!(memory(&radio) == original, "{mode}: every byte is back");
    }
    Ok(())
}

/// The radio has to report the mode that was written.
#[tokio::test]
async fn the_mode_after_the_restart_is_checked() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let steps_seen = Arc::new(Mutex::new(None));
    let machine = radio.host().clone();
    let seen = Arc::clone(&steps_seen);
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            // Somebody turns the mode on at the radio.
            machine.machine().set_gateway(1);
            if let Ok(mut seen) = seen.lock() {
                *seen = Some(step);
            }
        }
    });
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), [Setting::BeepVolume.to("Level 3")?])
            .await,
    )?;
    assert!(
        matches!(
            error.failure(),
            Failure::NoAnswer(crate::radio::readiness::ReadinessError::GatewayMismatch {
                required: DvGatewayMode::Off,
                actual: DvGatewayMode::Direct,
            })
        ),
        "{error}"
    );
    assert_eq!(error.written(), Written::Everything, "{error}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_call_that_gives_its_port_away_does_not_wait_for_it() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let changes = || -> Result<[Change; 2], Box<dyn std::error::Error>> {
        Ok([
            Setting::DvGatewayInterface.to("USB (Main Unit)")?,
            Setting::DvGatewayMode.to("Terminal Mode")?,
        ])
    };
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), changes()?)
            .await,
    )?;
    assert!(
        error.to_string().contains("Change::allow_disconnect"),
        "{error}"
    );

    let steps_seen = watch(&mut radio);
    let changes = changes()?.map(Change::allow_disconnect);
    let report = radio
        .change_settings(folder.file("b.d750"), changes)
        .await?;
    assert_eq!(
        taken(&steps_seen).last(),
        Some(&SessionStep::Writing(Progress { done: 2, total: 2 })),
        "it does not wait for the restart"
    );
    assert_eq!(radio.host().machine().gateway, 2);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(_)),
        "a modem is there now: {error}"
    );

    let mut panel = TmD750::at_with(radio.host().clone(), PANEL)?;
    let _undone = panel
        .change_settings(folder.file("c.d750"), report.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// DV Data Mode takes the port that Menu 985 names, which this computer uses.
#[tokio::test]
async fn a_data_mode_at_the_port_in_use_has_to_be_allowed() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let original = memory(&radio);
    let change = Setting::DvDataMode.to("On")?.allow_transmit();
    let refused = radio.change_settings(folder.file("a.d750"), [change.clone()]);
    let error = failed(refused.await)?;
    assert!(
        error.to_string().contains("Change::allow_disconnect"),
        "{error}"
    );
    assert!(memory(&radio) == original, "nothing was written");
    let report = radio
        .change_settings(folder.file("b.d750"), [change.allow_disconnect()])
        .await?;
    assert_eq!(report.changed().len(), 1);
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
    assert_eq!(opens_and_closes(&radio), (1, 1));
    assert!(
        matches!(found(radio.host().clone()), Err(FindError::NoRadio)),
        "the port is gone"
    );
    Ok(())
}
