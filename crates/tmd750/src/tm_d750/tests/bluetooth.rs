//! The radio over Bluetooth, with its USB ports connected or not.

use std::num::NonZeroU32;

use ax25_codec::Ax25Packet;
use kenwood_transport::TransportError;
use kiss_link::Received;
use tokio::time::Instant;

use super::terminal::{changed, version};
use super::*;
use crate::memory::StartupPicture;
use crate::radio::readiness::BLUETOOTH_SETTLE;
use crate::settings::PlanError;
use crate::tm_d750::simulator::{BLUETOOTH_ANSWERS, BLUETOOTH_PAUSE, KISS};
use crate::types::DvGatewayMode;

type TestError = Box<dyn std::error::Error>;

const MAIN: &[Interface] = &[Interface::MainUnitUsb];
pub(super) const BOTH: &[Interface] = &[Interface::MainUnitUsb, Interface::PanelUsb];

/// A computer with a radio whose Bluetooth is on in the profile in use,
/// connected by these USB ports, too.
fn computer(usb: &[Interface]) -> Result<Computer, TestError> {
    let on = Setting::Bluetooth.to("On")?;
    let settings = Settings::new(stored(factory()?.configuration(), &[on])?)?;
    let mut computer = Computer::with(&settings);
    computer.ports = usb
        .iter()
        .map(|interface| match interface {
            Interface::PanelUsb => port(PANEL, true),
            _ => port(MAIN_UNIT, false),
        })
        .collect();
    Ok(computer)
}

/// Where the paired radio is.
fn endpoint() -> Result<Endpoint, TestError> {
    Ok(Endpoint::Bluetooth {
        address: PAIRED.parse()?,
        channel: None,
    })
}

/// The radio of [`computer`] over Bluetooth.
pub(super) fn paired(usb: &[Interface]) -> Result<TmD750<Computer>, TestError> {
    Ok(TmD750::with_host(computer(usb)?, endpoint()?))
}

#[tokio::test(start_paused = true)]
async fn everything_works_without_a_cable() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = paired(&[])?;
    let original = memory(&radio);
    assert_eq!(
        radio.read_settings().await?.get(Setting::BeepVolume),
        "Level 5"
    );
    let saved = folder.file("saved.d750");
    let _held = radio.back_up(&saved).await?;
    let report = radio
        .change_settings(folder.file("a.d750"), two_pages()?)
        .await?;
    assert_eq!(report.changed().len(), 2, "{report}");
    let report = radio
        .change_settings(folder.file("b.d750"), [Setting::VoxGain.to(7)?])
        .await?;
    assert_eq!(report.backup_file(), None, "a command did it: {report}");
    let louder = Setting::BeepVolume.to("Level 7")?;
    let report = radio
        .change_memory(folder.file("c.d750"), move |memory| {
            memory.change_settings([louder])?;
            Ok(())
        })
        .await?;
    assert_eq!(report.changed().len(), 1, "{report}");
    let report = radio.restore(folder.file("d.d750"), &saved).await?;
    assert_eq!(report.changed().len(), 3, "{report}");
    assert!(memory(&radio) == original, "every byte is back");

    let status = radio.read_status().await?;
    assert_eq!(status.gateway(), DvGatewayMode::Off);
    let mut live = radio.watch().await?;
    radio.host().machine().gateway = 1;
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "DV Gateway: Off -> Direct");
    drop(live);
    let mut connection = radio.connect().await?;
    assert_eq!(connection.get_vox_gain().await?.as_raw(), 4);
    drop(connection);

    let red = StartupPicture::from_rgb(&[255, 0, 0].repeat(320 * 240))?;
    let _report = radio
        .change_startup_picture(folder.file("old.bmp"), &red)
        .await?;
    assert_eq!(radio.read_startup_picture().await?, red);
    let _held = radio.reset(folder.file("e.d750"), ResetKind::Vfo).await?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let (opens, closes) = opens_and_closes(&radio);
    // Those of `watch` and `connect` are only dropped.
    assert_eq!(opens, closes + 2, "every other one was closed");
    Ok(())
}

/// The radio does not answer sooner over Bluetooth, and a call says so by
/// waiting. The first connection that it tries is the one that is made.
#[tokio::test(start_paused = true)]
async fn a_call_returns_when_the_radio_can_answer_again() -> TestResult {
    let mut radio = paired(&[])?;
    let _settings = radio.read_settings().await?;
    let returned = radio.host().now();
    assert!(
        returned >= BLUETOOTH_ANSWERS,
        "it has answered: {returned:?}"
    );
    assert_eq!(radio.host().machine().unreached, 0, "no try was wasted");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert_eq!(
        radio.host().now(),
        returned + BLUETOOTH_PAUSE,
        "only the pause between two connections"
    );
    Ok(())
}

/// The radio has just begun to start, and the computer takes it for connected.
#[tokio::test(start_paused = true)]
async fn a_paired_radio_that_starts_is_waited_for() -> TestResult {
    let minute = Duration::from_secs(60);
    let mut radio = paired(&[])?;
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(minute).await?;
    assert_eq!(radio.host().now(), BLUETOOTH_ANSWERS);
    assert_eq!(radio.host().machine().unreached, 1, "the old link ended");

    // A call that asks once fails when that link ends, and tries no longer.
    let began = radio.host().now();
    radio.host().machine().restart();
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::Bluetooth { .. }),
        "{error}"
    );
    let took = radio.host().now().saturating_sub(began);
    assert!(took < Duration::from_secs(6), "{took:?}");

    set_fault(&radio, Fault::OutOfReach);
    let began = radio.host().now();
    let error = failed(radio.wait_until_ready(minute).await)?;
    assert!(
        matches!(error.failure(), Failure::Bluetooth { .. }),
        "{error}"
    );
    let waited = radio.host().now().saturating_sub(began);
    assert!((60..100).contains(&waited.as_secs()), "{waited:?}");
    Ok(())
}

/// A [`Computer`] whose waits take as long as they say, so that a call can be
/// stopped meanwhile.
struct InTime(Computer);

impl ControlHost for InTime {
    type Connection = <Computer as ControlHost>::Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.0.enumerate()
    }

    fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send {
        self.0.open(endpoint, baud)
    }

    fn now(&self) -> Duration {
        self.0.now()
    }

    async fn wait(&mut self, duration: Duration) {
        let tick = Duration::from_millis(50);
        let end = self.now() + duration;
        while self.now() < end {
            tokio::time::sleep(tick).await;
            self.0.wait(tick).await;
        }
    }
}

/// Longer than the radio takes to start.
const LONG: Duration = Duration::from_secs(120);

/// How long the next call takes, `pause` after the last one.
async fn next_call(radio: &mut TmD750<InTime>, pause: Duration) -> Result<Duration, TestError> {
    tokio::time::sleep(pause).await;
    radio.host().0.machine().pass(pause);
    let began = radio.host().now();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(radio.host().now().saturating_sub(began))
}

/// A stop ends the wait for a radio that starts at once. The next call waits
/// for what is left of it, and makes two connections. After 3 seconds the old
/// link still stands, so a call that did not wait would lose a try.
#[tokio::test(start_paused = true)]
async fn the_next_call_waits_for_the_rest_of_a_start() -> TestResult {
    let second = Duration::from_secs(1);
    for (stopped_after, pause) in [
        (second * 3, Duration::ZERO),
        (second * 12, Duration::ZERO),
        (second * 12, LONG),
    ] {
        let mut radio = TmD750::with_host(InTime(computer(&[])?), endpoint()?);
        let restarting = at_step(&mut radio, SessionStep::Restarting);
        radio.stop_when(async move {
            let _reached = restarting.await;
            tokio::time::sleep(stopped_after).await;
        });
        let _settings = radio.read_settings().await?;
        let waited = radio.host().now();
        assert!(waited >= stopped_after, "{waited:?}");
        assert!(waited < stopped_after + second, "{waited:?}");

        // The stop was for the next call.
        radio.stop_handle().stopped().await;
        let took = next_call(&mut radio, pause).await?;
        let left = BLUETOOTH_ANSWERS.saturating_sub(waited + pause);
        assert_eq!(took, left + BLUETOOTH_PAUSE, "{stopped_after:?} {pause:?}");
        let unreached = radio.host().0.machine().unreached;
        assert_eq!(unreached, 0, "no try was wasted: {stopped_after:?}");
    }
    Ok(())
}

/// Nobody has waited for the end of the session of a dropped call. It counts
/// from when it was, not from when the next call finds out.
#[tokio::test(start_paused = true)]
async fn a_start_of_long_ago_is_not_waited_for() -> TestResult {
    let mut radio = TmD750::with_host(InTime(computer(&[])?), endpoint()?);
    let step = SessionStep::Reading(Progress {
        done: 3,
        total: Settings::pages().len(),
    });
    let reached = at_step(&mut radio, step);
    tokio::select! {
        biased;
        message = reached => message?,
        result = radio.read_settings() => {
            return Err(format!("it ended before {step}: {result:?}").into());
        }
    }
    let took = next_call(&mut radio, LONG).await?;
    assert_eq!(
        took, BLUETOOTH_PAUSE,
        "two connections, one after the other"
    );
    Ok(())
}

/// A session that waits for the panel's clock can last longer than the wait for
/// a start, which counts from the end of the session all the same.
#[tokio::test(start_paused = true)]
async fn a_start_counts_from_the_end_of_a_dropped_session() -> TestResult {
    let folder = Folder::new()?;
    let on = Setting::NtpAutoCorrection.to("On")?;
    let off = Setting::NtpAutoCorrection.to("Off")?;
    let mut radio = TmD750::with_host(InTime(computer(&[])?), endpoint()?);
    let _started = radio.change_settings(folder.file("a.d750"), [on]).await?;
    let waiting = at_step(&mut radio, SessionStep::AwaitingClock);
    let dropped = async {
        let reached = waiting.await;
        tokio::time::sleep(BLUETOOTH_SETTLE).await;
        reached
    };
    tokio::select! {
        biased;
        reached = dropped => reached?,
        result = radio.change_settings(folder.file("b.d750"), [off]) => {
            return Err(format!("it ended before it was dropped: {result:?}").into());
        }
    }
    let took = next_call(&mut radio, Duration::ZERO).await?;
    assert_eq!(took, BLUETOOTH_ANSWERS + BLUETOOTH_PAUSE);
    let unreached = radio.host().0.machine().unreached;
    assert_eq!(unreached, 0, "no try was wasted");
    Ok(())
}

/// What another program sends at a USB port could end programming mode, too.
#[tokio::test(start_paused = true)]
async fn a_session_holds_the_usb_ports() -> TestResult {
    let mut radio = paired(BOTH)?;
    let _settings = radio.read_settings().await?;
    assert_eq!(
        connections(&radio),
        [
            "+ bluetooth",
            "+ main unit",
            "+ panel",
            "- bluetooth",
            "- main unit",
            "- panel",
            "+ bluetooth",
            "- bluetooth",
        ]
    );

    let mut radio = paired(BOTH)?;
    set_fault(&radio, Fault::PortBusy(Interface::PanelUsb));
    let error = failed(radio.read_settings().await)?;
    assert!(
        matches!(error.failure(), Failure::OtherPortInUse { port } if port == PANEL),
        "{error}"
    );
    assert!(!was_programmed(&radio), "it is refused before that");
    assert_eq!(
        connections(&radio),
        ["+ bluetooth", "+ main unit", "- main unit", "- bluetooth"],
        "all closed"
    );
    let gain = radio.read_setting(Setting::VoxGain).await?;
    assert_eq!(gain, "4", "a command needs one connection");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn turning_bluetooth_off_has_to_be_allowed() -> TestResult {
    let folder = Folder::new()?;
    let off = Setting::Bluetooth.to("Off")?;
    let mut radio = paired(BOTH)?;
    let original = memory(&radio);
    let refused = "Menu 930 Bluetooth: with Off the computer can lose the radio until this is \
                   changed back at the radio; Change::allow_disconnect accepts that; nothing was \
                   changed";
    let backup = folder.file("a.d750");
    let error = failed(radio.change_settings(&backup, [off.clone()]).await)?;
    assert_eq!(error.to_string(), refused);
    assert_eq!(heard(&radio), Vec::<String>::new(), "nothing was sent");

    // These depend on what the radio holds.
    let in_use = off.clone().in_profile(Profile::PmOff);
    let recall = Setting::ActiveProfile.to("PM1")?;
    for change in [in_use, recall] {
        let error = failed(radio.change_settings(&backup, [change]).await)?;
        assert_eq!(error.to_string(), refused);
    }
    let stored_off = off.clone();
    let change = move |memory: &mut Configuration| {
        memory.change_settings([stored_off])?;
        Ok(())
    };
    let in_change = radio.change_memory(&backup, change).await;
    let reset = |memory: &mut Configuration| Ok(memory.reset_profile(Profile::PmOff)?);
    let by_reset = radio.change_memory(&backup, reset).await;
    for refused in [in_change, by_reset] {
        let error = failed(refused)?;
        assert!(
            matches!(
                error.failure(),
                Failure::Refused(PlanError::NotAllowed {
                    setting: Setting::Bluetooth,
                    ..
                })
            ),
            "{error}"
        );
    }
    assert!(memory(&radio) == original, "nothing was written");
    assert_eq!(folder.files()?, 0, "nothing to save");

    // In another profile it takes nothing away, and at a USB port neither.
    let other = off.clone().in_profile(Profile::Pm2);
    let _report = radio.change_settings(&backup, [other]).await?;
    let mut usb = found(radio.host().clone())?;
    let report = usb.change_settings(folder.file("b.d750"), [off]).await?;
    assert_eq!(report.to_string(), "Menu 930 Bluetooth: On -> Off");
    Ok(())
}

/// The default of Menu 930 is Off.
#[tokio::test(start_paused = true)]
async fn the_profile_in_use_is_reset_while_bluetooth_stays_on() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = paired(BOTH)?;
    let quiet = Setting::Beep.to("Off")?;
    let _report = radio
        .change_settings(folder.file("a.d750"), [quiet])
        .await?;
    let on = Setting::Bluetooth.to("On")?;
    let reset = move |memory: &mut Configuration| {
        memory.reset_profile(Profile::PmOff)?;
        memory.change_settings([on])?;
        Ok(())
    };
    let report = radio.change_memory(folder.file("b.d750"), reset).await?;
    let changed: Vec<String> = report.changed().iter().map(ToString::to_string).collect();
    assert_eq!(changed, ["Menu 920 Beep: Off -> On"]);
    assert_eq!(radio.read_settings().await?.get(Setting::Bluetooth), "On");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn bluetooth_that_may_be_turned_off_is_confirmed_first() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = paired(BOTH)?;
    let original = memory(&radio);
    let steps_seen = watch(&mut radio);
    let off = Setting::Bluetooth.to("Off")?.allow_disconnect();
    let report = radio.change_settings(&backup, [off]).await?;
    assert_eq!(
        report.to_string(),
        format!(
            "Menu 930 Bluetooth: On -> Off\nThe settings from before are in {}.",
            backup.display()
        )
    );
    assert_eq!(
        taken(&steps_seen).last(),
        Some(&SessionStep::Writing(Progress { done: 1, total: 1 })),
        "it does not wait for a radio that cannot come back"
    );
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(
        error.to_string(),
        "the radio at 00-11-22-33-44-55 was not reached over Bluetooth: RFCOMM connection failed: \
         host unreachable; nothing was changed; check that the radio is on and near, that \
         Bluetooth is on in its Menu 930, and that it is still paired"
    );

    let mut usb = found(radio.host().clone())?;
    let _undone = usb
        .change_settings(folder.file("between.d750"), report.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// The radio forgets this computer then, whatever is restored afterwards.
#[tokio::test(start_paused = true)]
async fn a_reset_that_unpairs_the_computer_is_refused() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = paired(BOTH)?;
    for kind in [ResetKind::Partial, ResetKind::Full] {
        let error = failed(radio.reset(&backup, kind).await)?;
        assert!(
            matches!(error.failure(), Failure::Unpairs { kind: refused } if *refused == kind),
            "{error}"
        );
        assert_eq!(error.written(), Written::Nothing);
    }
    assert_eq!(heard(&radio), Vec::<String>::new(), "nothing was sent");
    assert!(!backup.exists(), "nothing to save");
    Ok(())
}

/// Each of the interfaces can have the packets and the position.
#[tokio::test(start_paused = true)]
async fn packets_and_positions_come_where_the_menus_say() -> TestResult {
    let sent = Ax25Packet::from_text(b"W1AW>APZ001:>Hello")?;
    for (interface, place) in [
        (Interface::Bluetooth, "+ bluetooth"),
        (Interface::MainUnitUsb, "+ main unit"),
        (Interface::PanelUsb, "+ panel"),
    ] {
        let mut radio = paired(BOTH)?;
        radio.host().machine().gps_port = interface;
        let fix = radio.read_position().await?.ok_or("a fix")?;
        assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "{interface}: all closed");

        radio.host().machine().kiss_port = interface;
        let mut kiss = radio.enter_kiss(Band::B).await?;
        assert_eq!(
            connections(&radio).last().map(String::as_str),
            Some(place),
            "{interface}"
        );
        kiss.send_packet(&sent).await?;
        let received = tokio::time::timeout(Duration::from_secs(1), kiss.receive()).await??;
        assert_eq!(received, Received::Packet(sent.clone()), "{interface}");
        let _control = kiss.exit().await?;
        assert_eq!(radio.host().machine().tnc, (0, 0), "{interface}: off");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn data_that_goes_to_a_port_without_a_cable_is_an_error() -> TestResult {
    let mut radio = paired(&[])?;
    radio.host().machine().gps_port = Interface::PanelUsb;
    let error = failed(radio.read_position().await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::NoGpsData { .. })),
        "{error}"
    );
    radio.host().machine().kiss_port = Interface::PanelUsb;
    let error = failed(radio.enter_kiss(Band::A).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::KissOnOtherPort)),
        "{error}"
    );
    assert!(error.to_string().contains("Menu 984"), "{error}");
    assert_eq!(radio.host().machine().tnc, (1, 0), "APRS mode as before");
    Ok(())
}

/// A program was stopped in KISS mode over Bluetooth.
#[tokio::test(start_paused = true)]
async fn a_kiss_mode_that_was_left_on_ends_at_the_next_call() -> TestResult {
    let mut radio = paired(&[])?;
    radio.host().machine().kiss_port = Interface::Bluetooth;
    radio.host().machine().tnc = (KISS, 0);
    let _status = radio.read_status().await?;
    assert_eq!(radio.host().machine().tnc, (0, 0), "off");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn terminal_mode_takes_a_usb_port_and_leaves_bluetooth_for_commands() -> TestResult {
    let folder = Folder::new()?;
    let mode = || (Setting::DvGatewayMode, "Terminal Mode".to_owned());
    let port_of_mode = || (Setting::DvGatewayInterface, "USB (Main Unit)".to_owned());
    for (number, usb, modem_port, changes) in [
        (0, BOTH, "+ panel", vec![mode()]),
        (1, MAIN, "+ main unit", vec![port_of_mode(), mode()]),
    ] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let mut radio = paired(usb)?;
        let original = memory(&radio);
        let (mut modem, report) = radio.start_terminal(file("before")).await?;
        assert_eq!(changed(&report), changes, "{report}");
        assert_eq!(
            connections(&radio).last().map(String::as_str),
            Some(modem_port)
        );
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00");
        let status = radio.read_status().await?;
        assert_eq!(status.gateway(), DvGatewayMode::Terminal);
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "both work");
        drop(modem);
        let _undone = radio
            .change_settings(file("between"), report.undo())
            .await?;
        assert!(
            memory(&radio) == original,
            "{modem_port}: every byte is back"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn terminal_mode_without_a_port_for_the_modem_is_refused() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = paired(&[])?;
    let error = failed(radio.start_terminal(&backup).await)?;
    assert!(
        matches!(error.failure(), Failure::OtherPortMissing),
        "{error}"
    );

    // With Bluetooth in Menu 986 the modem would be where the commands go.
    let changes = [
        Setting::DvGatewayInterface.to("Bluetooth")?,
        Setting::DvGatewayMode.to("Terminal Mode")?,
    ];
    let error = failed(radio.change_settings(&backup, changes).await)?;
    assert_eq!(
        error.to_string(),
        "Menu 650 DV Gateway Mode: with Terminal Mode the computer can lose the radio until this \
         is changed back at the radio; Change::allow_disconnect accepts that; nothing was changed"
    );
    assert!(!was_programmed(&radio), "both are refused before that");
    assert!(!backup.exists(), "nothing to save");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_is_not_reached_is_named() -> TestResult {
    let mut radio = paired(&[])?;
    set_fault(&radio, Fault::OutOfReach);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::Bluetooth { radio, .. } if radio == PAIRED),
        "{error}"
    );

    // A connection takes long to fail, and a call that is stopped does not wait for
    // that.
    let began = Instant::now();
    radio.stop_when(tokio::time::sleep(Duration::from_secs(2)));
    let error = failed(radio.read_settings().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    assert!(began.elapsed() < Duration::from_secs(3), "at once");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_last_connection_is_waited_for_if_it_was_dropped() -> TestResult {
    let mut radio = paired(&[])?;
    drop(radio.connect().await?);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");

    let connection = radio.connect().await?;
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::PortInUse { port } if port == PAIRED),
        "it is still open: {error}"
    );
    drop(connection);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// Windows gives a paired radio a serial port, which says nothing about the
/// radio.
#[tokio::test(start_paused = true)]
async fn a_serial_port_for_bluetooth_works_alike() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut computer = computer(BOTH)?;
    computer.ports.push(SerialCandidate {
        path: "COM5".to_owned(),
        vid: None,
        pid: None,
    });
    let mut radio = TmD750::at_with(computer, "COM5")?;
    let _settings = radio.read_settings().await?;
    assert_eq!(
        connections(&radio).get(..3),
        Some(&["+ bluetooth", "+ main unit", "+ panel"].map(String::from)[..])
    );
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    let refused = radio.reset(&backup, ResetKind::Full).await;
    assert!(
        matches!(failed(refused)?.failure(), Failure::Unpairs { .. }),
        "the paired devices go"
    );
    let off = Setting::Bluetooth.to("Off")?;
    let refused = radio.change_settings(&backup, [off]).await;
    assert!(
        matches!(failed(refused)?.failure(), Failure::Refused(_)),
        "the connection goes"
    );
    set_fault(&radio, Fault::OutOfReach);
    let error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert!(
        matches!(error.failure(), Failure::Bluetooth { radio, .. } if radio == "COM5"),
        "{error}"
    );
    Ok(())
}

/// The host of a program that was built without Bluetooth.
struct WithoutBluetooth(Computer);

impl ControlHost for WithoutBluetooth {
    type Connection = <Computer as ControlHost>::Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.0.enumerate()
    }

    fn open(
        &mut self,
        _endpoint: &Endpoint,
        _baud: NonZeroU32,
    ) -> impl Future<Output = Result<Self::Connection, TransportError>> + Send {
        std::future::ready(Err(TransportError::BluetoothUnsupported))
    }

    fn now(&self) -> Duration {
        self.0.now()
    }
}

#[tokio::test(start_paused = true)]
async fn a_program_without_bluetooth_says_so_at_once() -> TestResult {
    let host = WithoutBluetooth(computer(&[])?);
    let mut radio = TmD750::with_host(host, endpoint()?);
    let began = Instant::now();
    let text = failed(radio.read_settings().await)?.to_string();
    assert!(text.contains("the feature bluetooth"), "{text}");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(1), "it tried again for {took:?}");
    Ok(())
}
