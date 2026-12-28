//! What a call of [`TmD750`] does besides its task: how it ends early, what it
//! does in the modes that take a port, which parts of the memory it saves and
//! puts back, and how it waits for a radio that starts again.

use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::Failure as CallFailure;
use kenwood_tmd750::transport::{
    Endpoint, Interface, KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID,
};
use kenwood_tmd750::types::{
    DvGatewayMode, Frequency, MemoryChannelAddress, Region, ResetKind, SelectableTncMode,
};
use kenwood_tmd750::{Band, Change, Channels, MemoryPart, Setting, TmD750};
use kenwood_transport::{Transport, TransportError};
use tmd750_emu::radio::{Direction, EmulatedHost, EmulatedRadio, Fault, Port};

use crate::checks::lists;
use crate::checks::one_call::{self, changed_in, regions_with};
use crate::support::{
    Failure, Findings, Numbered, PORTS_VANISH, TestResult, connect, differences, find_radio,
    gps_receiver, packet, paired, read_memory, received, switch_on, write_memory,
};

/// The name of the port that stands in for the one of the main unit.
const MAIN_UNIT: &str = "main unit";

/// A computer that is connected to a radio by both of its USB ports.
///
/// The emulated radio has no USB port of the main unit. Its Bluetooth stands in
/// for it: to the firmware it is another port that takes commands.
#[derive(Debug, Clone)]
pub(crate) struct BothPorts {
    computer: EmulatedHost,
    main_unit: Endpoint,
}

impl BothPorts {
    /// The one-call API at the port of the main unit, once the radio has started.
    pub(crate) async fn main_unit_of(emulated: &EmulatedRadio) -> Result<TmD750<Self>, Failure> {
        drop(emulated.connect(Port::PanelUsb).await?);
        let radio = TmD750::find_with(Self {
            computer: emulated.host(),
            main_unit: paired()?,
        })?;
        assert_eq!(
            radio.endpoint().interface(),
            Some(Interface::MainUnitUsb),
            "the port of the main unit is taken"
        );
        Ok(radio)
    }
}

impl ControlHost for BothPorts {
    type Connection = Numbered;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let mut ports = self.computer.enumerate()?;
        if !ports.is_empty() {
            ports.push(SerialCandidate {
                path: MAIN_UNIT.to_owned(),
                vid: Some(KENWOOD_VID),
                pid: Some(TMD750_MAIN_PID),
            });
        }
        Ok(ports)
    }

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> Result<Numbered, TransportError> {
        let opened = if endpoint.interface() == Some(Interface::MainUnitUsb) {
            let opened = self.computer.open(&self.main_unit, baud).await;
            opened.map_err(|error| match error {
                TransportError::RfcommConnect(source) => TransportError::Open {
                    path: MAIN_UNIT.to_owned(),
                    source,
                },
                error => error,
            })
        } else {
            self.computer.open(endpoint, baud).await
        };
        opened.map(Numbered::new)
    }

    fn now(&self) -> Duration {
        self.computer.now()
    }
}

/// Makes a test of each check that changes the radio and changes it back.
/// Nothing else is different then.
macro_rules! leaves_no_trace {
    ($($check:ident),+ $(,)?) => { $(
        #[tokio::test(start_paused = true)]
        #[ignore = "requires a TM-D750 deck image"]
        async fn $check() -> TestResult {
            let files = tempfile::tempdir()?;
            let emulated = switch_on()?;
            let before = read_memory(&emulated).await?;
            let mut radio = find_radio(&emulated).await?;
            let mut findings = Findings::default();
            one_call::$check(&mut radio, files.path(), &mut findings).await?;
            drop(radio);
            let differences = differences(&before, &read_memory(&emulated).await?)?;
            findings.holds(differences.is_empty(), format!("changed: {differences:?}"));
            findings.conclude()
        }
    )+ };
}

leaves_no_trace! {
    a_call_is_dropped_anywhere,
    a_profile_is_reset,
    a_radio_that_starts_is_waited_for,
    a_signal_stops_a_call,
    a_slow_display_does_not_end_a_call,
    settings_are_changed_in_direct_mode,
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_part_is_put_back() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut radio = find_radio(&switch_on()?).await?;
    let mut findings = Findings::default();
    one_call::every_part_is_put_back(&mut radio, files.path(), &mut findings).await?;
    findings.conclude()
}

/// The next call waits for a radio that starts again because of what a program
/// did over the connection of [`TmD750::connect`].
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_waits_after_a_session_of_the_program() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let mut control = radio.connect().await?;
    control.enter_mcp().await?.exit().await?;
    drop(control);
    let _status = radio.read_status().await?;

    let mut control = radio.connect().await?;
    control.reset(ResetKind::Vfo).await?;
    drop(control);
    let _gain = radio.read_setting(Setting::VoxGain).await?;
    Ok(())
}

/// From the middle of a backup on, nothing that the radio sends arrives. The
/// call gives up, and the radio hears its last exit and starts again. So the
/// next call works, and nobody has to turn the radio off.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_works_after_one_that_got_no_more_answers() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = files.path().join("before.d750");
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    emulated.add_fault(Fault::lost(Direction::ToComputer).after(1_000))?;
    for _ in 1..100 {
        emulated.add_fault(Fault::lost(Direction::ToComputer))?;
    }
    let error = radio.back_up(&file).await.err().ok_or("no more answers")?;
    assert!(matches!(error.failure(), CallFailure::CutOff), "{error}");
    assert!(!file.exists(), "there is no part of a backup");

    // The rest of the faults must not happen to the next call.
    tokio::time::sleep(PORTS_VANISH).await;
    let mut port = emulated.connect(Port::PanelUsb).await?;
    while emulated.waiting_faults()? > 0 {
        port.write(b"ID\r").await?;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(port);
    let _held = radio.back_up(&file).await?;
    assert!(file.exists(), "the whole backup");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_becomes_a_modem_and_a_radio_again() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    use_terminal_mode(&mut radio).await?;
    drop(radio);
    let differences = differences(&before, &read_memory(&emulated).await?)?;
    assert_eq!(differences, Vec::<String>::new(), "as before");
    Ok(())
}

/// Turn Terminal Mode on with the modem at the panel's port, use both ports,
/// and turn it off.
pub(crate) async fn use_terminal_mode<H: ControlHost>(radio: &mut TmD750<H>) -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let (mut modem, report) = radio.start_terminal(file("before")).await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    assert_eq!(changed, [Setting::DvGatewayMode], "{report}");

    // The modem says what it is, and the other port takes commands.
    let version = b"\xE0\x13\x00\x01TM-D750 RTM1.00";
    modem.write(b"\xE0\x03\x00").await?;
    assert_eq!(received(&mut modem).await?, version, "a modem");
    let gateway = radio.read_status().await?.gateway();
    assert_eq!(gateway, DvGatewayMode::Terminal, "the mode is on");
    modem.write(b"\xE0\x03\x00").await?;
    assert_eq!(received(&mut modem).await?, version, "it stays");

    // Programming mode needs the port of the modem, too.
    let busy = radio.change_settings(file("busy"), report.undo()).await;
    let busy = busy.err().ok_or("the modem is still open")?;
    assert!(
        matches!(busy.failure(), CallFailure::OtherPortInUse { .. }),
        "{busy}"
    );
    drop(modem);

    // Another program finds the mode on, and gets the modem without a change.
    let (modem, again) = radio.start_terminal(file("again")).await?;
    assert_eq!(again.changed(), [], "{again}");
    drop(modem);

    let _undone = radio
        .change_settings(file("between"), report.undo())
        .await?;
    let gateway = radio.read_status().await?.gateway();
    assert_eq!(gateway, DvGatewayMode::Off, "it is a radio again");
    Ok(())
}

/// Menu 982 names the port that gets the data of the receiver.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_position_is_read_at_the_other_port() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let to_panel = Setting::GpsOutputInterface.to("USB (Panel)")?;
    let _report = radio
        .change_settings(files.path().join("before.d750"), [to_panel])
        .await?;
    let fix = tokio::select! {
        ended = gps_receiver(&emulated) => return Err(format!("{ended:?}").into()),
        fix = radio.read_position() => fix?.ok_or("no fix")?,
    };
    assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
    let interface = radio.endpoint().interface();
    assert_eq!(
        interface,
        Some(Interface::MainUnitUsb),
        "commands go where they went"
    );
    let status = radio.read_status().await?;
    assert!(!status.gps().pc_output, "the output is off again");
    Ok(())
}

/// The radio sends the data of its receiver only for the time of a call, also
/// when that is dropped.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_dropped_call_ends_the_gps_data() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let mut observer = connect(&emulated, Port::Bluetooth).await?;
    assert!(
        !observer.get_gps_settings().await?.pc_output,
        "off at first"
    );
    let two_seconds = Duration::from_secs(2);
    let dropped = tokio::time::timeout(two_seconds, radio.read_position()).await;
    assert!(dropped.is_err(), "no receiver sends data: {dropped:?}");
    assert!(observer.get_gps_settings().await?.pc_output, "it is on");
    let status = radio.read_status().await?;
    assert!(!status.gps().pc_output, "the output is off again");
    Ok(())
}

/// The lists that a standard backup leaves out.
const LISTS: [MemoryPart; 4] = [
    MemoryPart::AccessPoints,
    MemoryPart::PairedDevices,
    MemoryPart::PositionMemory,
    MemoryPart::ReceivedLists,
];

/// A frequency that is not the one of a new radio.
const TUNED: u32 = 146_520_000;

/// The recorded voice messages are not in a backup, and their list stays with
/// them. The D-STAR data mode is no matter of a restore either.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_restore_leaves_the_voice_messages_and_the_data_mode() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let _held = radio.back_up(file("old")).await?;
    drop(radio);

    // As if the user had recorded messages and turned on the data mode since then.
    let recordings = Region::new(0x4_CE00, 0x4_CE80)?;
    let data_mode = Region::new(0x1A22, 0x1A23)?;
    let now = read_memory(&emulated).await?;
    let mut later = now.clone();
    later.bytes_mut(recordings)?.fill(0x31);
    later.bytes_mut(data_mode)?.fill(1);
    later.change_settings([Setting::Beep.to("Off")?])?;
    let _memory = write_memory(&emulated, &now.replacements(&later)?).await?;

    let mut radio = find_radio(&emulated).await?;
    let _report = radio.restore(file("later"), file("old")).await?;
    let restored = radio.read_memory(&regions::menu_regions()).await?;
    assert_eq!(restored.bytes(recordings)?, [0x31; 0x80], "the recordings");
    assert_eq!(restored.bytes(data_mode)?, [1], "the data mode");
    assert!(radio.read_setting(Setting::Beep).await?.is_on(), "the rest");
    Ok(())
}

/// What a standard backup leaves out, where it is, and whether a partial reset
/// erases it. A full reset erases all of it, and a VFO reset nothing.
fn lists_in_a_reset() -> [(&'static str, Vec<Region>, bool); 5] {
    let aprs = [regions::APRS_STATIONS, regions::APRS_MESSAGES].concat();
    let mut calls = regions::RX_HISTORY.to_vec();
    calls.extend([regions::TX_HISTORY, regions::LINK_HISTORY]);
    [
        ("networks", MemoryPart::AccessPoints.regions(), true),
        ("paired devices", MemoryPart::PairedDevices.regions(), true),
        ("positions", MemoryPart::PositionMemory.regions(), false),
        ("APRS stations and messages", aprs, false),
        ("D-STAR calls", calls, true),
    ]
}

/// Everything that a reset erases is in the file that was saved before, and
/// comes back from there. APRS mode, in which the radio transmits by itself,
/// comes back when that is allowed.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_reset_is_taken_back_with_its_backup() -> TestResult {
    let files = tempfile::tempdir()?;
    for kind in [ResetKind::Vfo, ResetKind::Partial, ResetKind::Full] {
        let is_full = kind == ResetKind::Full;
        let file = |name: &str| files.path().join(format!("{kind}, {name}"));
        let emulated = switch_on()?;
        let mut radio = find_radio(&emulated).await?;
        let _report = radio
            .change_memory_with(file("new"), &LISTS, lists::fill)
            .await?;
        let mut control = radio.connect().await?;
        control
            .set_frequency(Band::A, Frequency::new(TUNED)?)
            .await?;
        control
            .set_tnc_mode(SelectableTncMode::Aprs, Band::A)
            .await?;
        emulated.receive_packet(&packet("!4142.87N/07243.65W-Test")?)?;
        tokio::time::sleep(Duration::from_secs(2)).await;
        drop(control);
        let filled = radio.read_memory(&regions_with(&LISTS)).await?;

        let held = radio.reset(file("held"), kind).await?;
        let band = radio.read_status().await?;
        let frequency = band.band(Band::A).frequency().as_hz();
        assert_ne!(frequency, TUNED, "{kind}: the VFO is reset");
        let after = radio.read_memory(&regions_with(&LISTS)).await?;
        for (list, regions, in_a_partial_reset) in lists_in_a_reset() {
            let changed = changed_in(&filled, &after, &regions)?;
            let is_erased = is_full || (kind == ResetKind::Partial && in_a_partial_reset);
            assert_eq!(!changed.is_empty(), is_erased, "{kind}: {list}");
        }
        let channel = MemoryChannelAddress::regular(5)?;
        let channels = Channels::read(&after)?;
        let is_empty = channels.entry(channel)?.record().is_none();
        assert_eq!(is_empty, is_full, "{kind}: the channels");

        // The file of a VFO reset has none of the lists, and needs none.
        let parts: &[MemoryPart] = if kind == ResetKind::Vfo {
            &[]
        } else {
            assert_eq!(held.parts(), MemoryPart::ALL, "{kind}: the file");
            &LISTS
        };
        let report = radio
            .restore_with(file("reset"), file("held"), parts)
            .await?;
        let kept: Vec<Setting> = report.kept().iter().map(Difference::setting).collect();
        assert_eq!(kept, [Setting::TncMode], "{kind}: {report}");
        let allowed = report.kept().iter().filter_map(Difference::to_change);
        let _report = radio
            .change_settings(file("kept"), allowed.map(Change::allow_transmit))
            .await?;
        let restored = radio.read_memory(&regions_with(&LISTS)).await?;
        let changed = changed_in(&filled, &restored, &regions_with(&LISTS))?;
        assert_eq!(changed, Vec::<String>::new(), "{kind}: as before");
    }
    Ok(())
}
