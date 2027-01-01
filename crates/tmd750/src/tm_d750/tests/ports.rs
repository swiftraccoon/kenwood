//! The two USB ports of the radio, and the modes that take one.

use super::display::Run;
use super::dstar_data::set_to_dv;
use super::settings::{gateway, on};
use super::terminal::version;
use super::wlan::reached;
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
pub(super) fn another() -> Result<Computer, Box<dyn std::error::Error>> {
    let mut other = Computer::with(&factory()?);
    other.ports = vec![
        port(OTHER_MAIN_UNIT, false),
        port("/dev/cu.usbmodem0x002", true),
    ];
    let mut machine = other.machine();
    machine.replace();
    *machine.memory.get_mut(0x5_0516).ok_or("VOX Gain")? = 7;
    drop(machine);
    Ok(other)
}

/// A computer with two radios, each connected by both of its ports, and the
/// second radio alone.
pub(super) fn two_radios() -> Result<(Computer, Computer), Box<dyn std::error::Error>> {
    let other = another()?;
    let mut computer = both()?;
    computer.others.push(other.clone());
    Ok((computer, other))
}

/// Like [`two_radios`], but with one cable each: the first radio by its port
/// `own`, and the second one by the other kind of port. They look like one
/// radio with two cables.
pub(super) fn two_radios_with_one_cable_each(
    own: Interface,
) -> Result<(Computer, Computer), Box<dyn std::error::Error>> {
    let mut other = another()?;
    other.ports.retain(|port| port.interface() != Some(own));
    let mut computer = both()?;
    computer.ports.retain(|port| port.interface() == Some(own));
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

/// The port of this radio's panel goes away for a moment after a start, and
/// that of the other one stays. A port that is a modem tells no serial number.
#[tokio::test(start_paused = true)]
async fn the_panel_of_another_radio_becomes_no_modem() -> TestResult {
    let folder = Folder::new()?;
    for gateway in [0, 2] {
        let (computer, other) = two_radios()?;
        for radio in [&computer, &other] {
            radio.machine().set_gateway(gateway);
        }
        let mut radio = TmD750::at_with(computer, MAIN_UNIT)?;
        radio.host().machine().restart();
        let _identity = radio.wait_until_ready(Duration::from_secs(60)).await?;
        let ready = radio.host().now();
        let error = failed(radio.start_terminal(folder.file("a.d750")).await)?;
        assert!(
            matches!(error.failure(), Failure::OtherPortMissing),
            "{gateway}: {error}"
        );
        assert_eq!(radio.host().now(), ready, "{gateway}: at once");
        assert_eq!(other.machine().heard, Vec::<String>::new(), "{gateway}");
    }
    Ok(())
}

/// Both ports of this radio go away when it starts again, so the ones that stay
/// are those of the other one.
#[tokio::test(start_paused = true)]
async fn a_session_shows_which_panel_belongs_to_the_radio() -> TestResult {
    let folder = Folder::new()?;
    for gateway in [0, 2] {
        let (computer, other) = two_radios()?;
        computer.machine().set_gateway(gateway);
        let mut radio = TmD750::at_with(computer, MAIN_UNIT)?;
        let _settings = radio.read_settings().await?;
        let file = folder.file(&format!("{gateway}.d750"));
        let (mut modem, _report) = radio.start_terminal(file).await?;
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "{gateway}");
        assert_eq!(other.machine().heard, Vec::<String>::new(), "{gateway}");
    }
    Ok(())
}

/// The computer was busy, and looks when the panel's port is back already. That
/// one stays a port of this radio.
#[tokio::test(start_paused = true)]
async fn a_port_that_is_back_early_is_not_taken_for_one_of_another_radio() -> TestResult {
    let mut radio = TmD750::at_with(both()?, MAIN_UNIT)?;
    let computer = radio.host().clone();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            computer.machine().pass(Duration::from_millis(3_500));
        }
    });
    let _settings = radio.read_settings().await?;
    let _settings = radio.read_settings().await?;
    let mut held = connections(&radio);
    held.retain(|line| line == "+ panel");
    assert_eq!(held.len(), 2, "it is held in both sessions");
    Ok(())
}

/// So nothing says whether the other port belongs to this radio.
#[tokio::test(start_paused = true)]
async fn ports_that_do_not_go_away_stay_those_of_the_radio() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = TmD750::at_with(both()?, MAIN_UNIT)?;
    set_fault(&radio, Fault::PortsStayListed);
    let original = memory(&radio);
    let _settings = radio.read_settings().await?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let run = radio.run_dstar_data(folder.file("before.d750"), async |_data| {
        Err("the program has run".into())
    });
    let error = error_of(run.await)?;
    assert!(
        matches!(&error, RunError::NotStarted(error)
            if matches!(error.failure(), Failure::OtherPortMissing)),
        "{error}"
    );
    assert!(memory(&radio) == original, "every byte is back");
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
             connect the first one again, or name its port with TmD750::at"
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
    radio.host().machine().replace();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let _settings = radio.read_settings().await?;
    Ok(())
}

/// Calls that connect to the radio more than once.
#[derive(Debug, Clone, Copy)]
enum Call {
    Read,
    Change,
    /// The first connection finds out that the command does not do here.
    ChangeByCommand,
    Reset,
    WlanOff,
    StartTerminal,
    Terminal,
    DstarData,
}

impl Call {
    async fn make(self, radio: &mut TmD750<Computer>, backup: PathBuf) -> TestResult {
        match self {
            Self::Read => {
                let _settings = radio.read_settings().await?;
            }
            Self::Change => {
                let _report = radio.change_settings(backup, two_pages()?).await?;
            }
            Self::ChangeByCommand => {
                let changes = on("B Band")?;
                let _report = radio.change_settings(backup, changes).await?;
            }
            Self::Reset => {
                let _held = radio.reset(backup, ResetKind::Vfo).await?;
            }
            Self::WlanOff => {
                let _profiles = radio.turn_wlan_off().await?;
            }
            Self::StartTerminal => {
                let _modem = radio.start_terminal(backup).await?;
            }
            Self::Terminal => Run::Terminal.start(radio, backup, || {}).await?,
            Self::DstarData => Run::DstarData.start(radio, backup, || {}).await?,
        }
        Ok(())
    }

    /// A radio with WLAN on where that means more connections.
    fn radio(self) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
        let with_wlan: &[Profile] = match self {
            Self::ChangeByCommand => {
                let settings = gateway("Terminal Mode", "A Band", true)?;
                return Ok(found(Computer::with(&settings))?);
            }
            Self::Read | Self::Change | Self::WlanOff => &[Profile::PmOff, Profile::Pm3],
            Self::Reset | Self::StartTerminal | Self::Terminal | Self::DstarData => &[],
        };
        let radio = reached(Interface::PanelUsb, with_wlan)?;
        set_to_dv(&radio);
        Ok(radio)
    }
}

/// Somebody changes the cable over to another radio during a call. The other
/// one is asked who it is, and is left alone then.
#[tokio::test(start_paused = true)]
async fn a_call_works_with_the_radio_that_answered_first() -> TestResult {
    let folder = Folder::new()?;
    for call in [
        Call::Read,
        Call::Change,
        Call::ChangeByCommand,
        Call::Reset,
        Call::WlanOff,
        Call::StartTerminal,
        Call::Terminal,
        Call::DstarData,
    ] {
        let file = |number: usize| folder.file(&format!("{call:?}{number}.d750"));
        let mut radio = call.radio()?;
        call.make(&mut radio, file(0)).await?;
        let connections = when_none_was_open(&connections(&radio));
        let mut refused = 0;
        for &number in connections.iter().skip(1) {
            let mut radio = call.radio()?;
            set_fault(&radio, Fault::ReplacedAt(number));
            let ended = call.make(&mut radio, file(number)).await;
            let mut opens = 0;
            let heard = heard(&radio);
            let asked = heard.iter().filter(|line| {
                opens += usize::from(line.starts_with('+'));
                opens >= number && !line.starts_with(['+', '-'])
            });
            for line in asked {
                assert!(
                    ["ID", "TY", "AE", "FV", "GW"].contains(&line.as_str()),
                    "{call:?}: it got {line} on connection {number} of {connections:?}"
                );
            }
            if let Err(error) = ended {
                let text = error.to_string();
                assert!(text.contains("another TM-D750 than before"), "{text}");
                refused += 1;
            }
        }
        assert!(refused > 0, "{call:?}: {connections:?}");
    }
    Ok(())
}

/// The numbers of the connections, counted from 1, that were opened while no
/// other one was open. Only then can somebody change the cable over.
fn when_none_was_open(connections: &[String]) -> Vec<usize> {
    let (mut opens, mut closes) = (0, 0);
    let mut numbers = Vec::new();
    for connection in connections {
        if connection.starts_with('+') {
            if opens == closes {
                numbers.push(opens + 1);
            }
            opens += 1;
        } else {
            closes += 1;
        }
    }
    numbers
}

/// The first radio comes back, and the next call turns WLAN on again there.
#[tokio::test(start_paused = true)]
async fn an_error_names_the_radio_in_which_wlan_is_off() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = reached(Interface::MainUnitUsb, &[Profile::PmOff])?;
    let before = memory(&radio);
    let computer = radio.host().clone();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            computer.machine().replace();
        }
    });
    let changes = radio.change_settings(folder.file("a.d750"), two_pages()?);
    let error = failed(changes.await)?;
    assert_eq!(
        error.to_string(),
        "another TM-D750 than before answers at /dev/cu.usbmodem101; nothing was changed, \
         but WLAN is off in PM Off of the first one now (Menu 710 turns it on); \
         connect the first one again, or name its port with TmD750::at"
    );
    assert_eq!(error.written(), Written::Partly);
    let undo: Vec<String> = error.undo().iter().map(Change::to_string).collect();
    assert_eq!(undo, ["Menu 710 WLAN in PM Off: On"]);

    radio.on_progress(|_step| {});
    {
        let mut machine = radio.host().machine();
        machine.panel_serial = "A1234567";
        let _other = machine.readings.insert("AE", "AE A1234567,K01");
    }
    let _settings = radio.read_settings().await?;
    assert!(memory(&radio) == before, "every byte is back");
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
