//! What a call of [`TmD750`] does besides its task: how it ends early, what it
//! does in the modes that take a port, which parts of the memory it saves and
//! puts back, and how it waits for a radio that starts again.

use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use kenwood_tmd750::memory::dtmf::{DtmfChannel, DtmfEntry, DtmfMemories};
use kenwood_tmd750::memory::position::{PositionMemory, StoredPosition};
use kenwood_tmd750::memory::{
    AccessPoint, AccessPointList, AccessPointSecurity, PairedDevice, PairedDeviceList, StoredText,
};
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, SessionStep, Written};
use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID};
use kenwood_tmd750::types::{
    CatMemoryChannelRecord, Frequency, MemoryChannelAddress, Place, Region, SelectableTncMode,
};
use kenwood_tmd750::{
    Band, Change, Channels, Configuration, DvGatewayMode, MemoryPart, Profile, ResetKind, Setting,
    TmD750, UsbRole, regions,
};
use kenwood_transport::{Transport, TransportError};
use nmea_codec::RawSentence;
use tmd750_emu::radio::{Connection, EmulatedHost, EmulatedRadio, Port};
use tokio::sync::Notify;

use crate::channels::plain;
use crate::support::{
    Failure, TestResult, connect, differences, find_radio, packet, read_memory, received,
    switch_on, write_memory,
};

/// A port of a radio that has a serial number, by which [`TmD750`] knows that two
/// ports are of the same radio. The emulated radio has none, so this answers for it.
#[derive(Debug)]
struct Numbered {
    port: Connection,
    /// What was not read of the answer.
    answer: &'static [u8],
}

impl Transport for Numbered {
    fn uses_bluetooth(&self) -> bool {
        self.port.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.port.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data == b"AE\r" {
            self.answer = b"AE A1234567,K01\r";
            return Ok(());
        }
        self.port.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if self.answer.is_empty() {
            return self.port.read(buf).await;
        }
        io::Read::read(&mut self.answer, buf).map_err(TransportError::Read)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.port.close().await
    }
}

/// The name of the port that stands in for the one of the main unit.
const MAIN_UNIT: &str = "main unit";

/// A computer that is connected to a radio by both of its USB ports.
///
/// The emulated radio has no USB port of the main unit. Its Bluetooth stands in for
/// it: to the firmware it is another port that takes commands.
#[derive(Debug, Clone)]
struct BothPorts {
    radio: EmulatedRadio,
    panel: EmulatedHost,
}

impl BothPorts {
    /// The one-call API at the port of the main unit, once the radio has started.
    async fn main_unit_of(emulated: &EmulatedRadio) -> Result<TmD750<Self>, Failure> {
        drop(emulated.connect(Port::PanelUsb).await?);
        let computer = Self {
            radio: emulated.clone(),
            panel: emulated.host(),
        };
        let radio = TmD750::find_with(computer)?;
        assert_eq!(
            radio.port(),
            MAIN_UNIT,
            "the port of the main unit is taken"
        );
        Ok(radio)
    }
}

impl ControlHost for BothPorts {
    type Connection = Numbered;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let mut ports = self.panel.enumerate()?;
        if !ports.is_empty() {
            ports.push(SerialCandidate {
                path: MAIN_UNIT.to_owned(),
                vid: Some(KENWOOD_VID),
                pid: Some(TMD750_MAIN_PID),
            });
        }
        Ok(ports)
    }

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: NonZeroU32,
    ) -> Result<Numbered, TransportError> {
        let port = if endpoint.usb_role() == Some(UsbRole::MainUnit) {
            let opened = self.radio.open(Port::Bluetooth).map_err(io::Error::other);
            opened
                .and_then(|port| port.ok_or_else(|| io::ErrorKind::NotFound.into()))
                .map_err(|source| TransportError::Open {
                    path: endpoint.path.clone(),
                    source,
                })?
        } else {
            self.panel.open(endpoint, baud)?
        };
        Ok(Numbered { port, answer: b"" })
    }

    fn now(&self) -> Duration {
        self.radio.uptime()
    }
}

/// Wake `reached` when a call of `radio` comes to `step`.
fn at_step(radio: &mut TmD750<EmulatedHost>, step: SessionStep) -> Arc<Notify> {
    let reached = Arc::new(Notify::new());
    let tell = Arc::clone(&reached);
    radio.on_progress(move |now| {
        if now == step {
            tell.notify_one();
        }
    });
    reached
}

/// Two settings on different pages.
fn two_settings() -> Result<[Change; 2], Failure> {
    Ok([
        Setting::KissInterface.to("USB (Panel)")?,
        Setting::AprsStatusText1.to("Hello")?,
    ])
}

/// The program does not wait for the end of a call, such as with a time limit. The
/// radio leaves programming mode all the same, and nothing is half done.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_is_dropped_anywhere() -> TestResult {
    let files = tempfile::tempdir()?;
    let reading = SessionStep::Reading(Progress {
        done: 40,
        total: 1138,
    });
    let writing = SessionStep::Writing(Progress { done: 1, total: 2 });
    for (number, step, is_changed) in [
        (0, reading, false),
        (1, SessionStep::SavingBackup, false),
        (2, writing, true),
        (3, SessionStep::Restarting, true),
    ] {
        let emulated = switch_on()?;
        let before = read_memory(&emulated).await?;
        let mut radio = find_radio(&emulated).await?;
        let reached = at_step(&mut radio, step);
        let file = files.path().join(format!("{number}.d750"));
        tokio::select! {
            biased;
            () = reached.notified() => {}
            ended = radio.change_settings(&file, two_settings()?) => {
                return Err(format!("it ended before {step}: {ended:?}").into());
            }
        }
        let settings = radio
            .read_settings()
            .await
            .map_err(|error| format!("the call after {step}: {error}"))?;
        let texts = [
            settings.get(Setting::KissInterface).to_string(),
            settings.get(Setting::AprsStatusText1).to_string(),
        ];
        assert_eq!(texts[0] == "USB (Panel)", is_changed, "{step}: {texts:?}");
        assert_eq!(texts[1] == "Hello", is_changed, "{step}: {texts:?}");
        drop(radio);
        if !is_changed {
            let differences = differences(&before, &read_memory(&emulated).await?)?;
            assert_eq!(differences, Vec::<String>::new(), "{step}: as before");
        }
    }
    Ok(())
}

/// A signal such as Ctrl-C ends a call between two pages. The radio answers the
/// next one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_signal_stops_a_call() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let step = SessionStep::Reading(Progress {
        done: 40,
        total: 1138,
    });
    let signal = at_step(&mut radio, step);
    radio.stop_when(async move { signal.notified().await });
    let file = files.path().join("before.d750");
    let stopped = radio.change_settings(&file, two_settings()?).await;
    let error = stopped.err().ok_or("it was not stopped")?;
    assert!(matches!(error.failure(), CallFailure::Stopped), "{error}");
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert!(!error.needs_power_cycle(), "{error}");
    assert!(!file.exists(), "no backup");
    let settings = radio.read_settings().await?;
    assert_eq!(settings.get(Setting::AprsStatusText1), "");
    Ok(())
}

/// The next call waits for a radio that starts again because of what a program did
/// over the connection of [`TmD750::connect`].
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

/// Direct Mode takes no port. Settings are changed in it like in any other, and it
/// is turned off again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn settings_are_changed_in_direct_mode() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = find_radio(&emulated).await?;
    let mode = Setting::DvGatewayMode.to("Direct Mode")?;
    let on = radio.change_settings(file("on"), [mode]).await?;
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Direct);

    let beep = Setting::Beep.to("Off")?;
    let changed = radio.change_settings(file("beep"), [beep]).await?;
    assert!(radio.read_setting(Setting::Beep).await?.is_off());
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Direct);
    let _undone = radio
        .change_settings(file("no beep"), changed.undo())
        .await?;
    let _undone = radio.change_settings(file("off"), on.undo()).await?;
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
    drop(radio);
    let differences = differences(&before, &read_memory(&emulated).await?)?;
    assert_eq!(differences, Vec::<String>::new(), "as before");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_becomes_a_modem_and_a_radio_again() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let (mut modem, report) = radio.start_terminal(file("before")).await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    assert_eq!(changed, [Setting::DvGatewayMode], "{report}");

    // The modem says what it is, and the other port takes commands.
    let version = b"\xE0\x13\x00\x01TM-D750 RTM1.00";
    modem.write(b"\xE0\x03\x00").await?;
    assert_eq!(received(&mut modem.port).await?, version);
    let status = radio.read_status().await?;
    assert_eq!(status.gateway(), DvGatewayMode::Terminal);
    modem.write(b"\xE0\x03\x00").await?;
    assert_eq!(received(&mut modem.port).await?, version, "it stays");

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
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
    drop(radio);
    let differences = differences(&before, &read_memory(&emulated).await?)?;
    assert_eq!(differences, Vec::<String>::new(), "as before");
    Ok(())
}

/// A receiver that sends its data once a second, without end.
async fn gps_receiver(emulated: &EmulatedRadio) -> Result<std::convert::Infallible, Failure> {
    loop {
        for body in [
            "GNGGA,120000.000,4807.0380,N,01131.0000,E,1,08,0.9,545.4,M,46.9,M,,",
            "GNRMC,120000.000,A,4807.0380,N,01131.0000,E,022.4,084.4,010126,,,A",
        ] {
            emulated.receive_gps_sentence(RawSentence::new(body)?.as_str())?;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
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
    assert_eq!(radio.port(), MAIN_UNIT, "commands go where they went");
    let status = radio.read_status().await?;
    assert!(!status.gps().pc_output, "the output is off again");
    Ok(())
}

/// The radio sends the data of its receiver only for the time of a call, also when
/// that is dropped.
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

/// Store something in every list that a reset can erase, and change settings of two
/// profiles.
fn fill(memory: &mut Configuration) -> TestResult {
    let mut networks = AccessPointList::read(memory)?;
    let network = AccessPoint::new("Example", AccessPointSecurity::Wpa2Psk, "test only")?;
    networks.set(6, network)?;
    networks.store(memory)?;

    let mut devices = PairedDeviceList::read(memory)?;
    let device = PairedDevice::new("Headset", [1, 2, 3, 4, 5, 6], [0; 10])?;
    devices.insert(0, device)?;
    devices.store(memory)?;

    let mut positions = PositionMemory::read(memory)?;
    let place = Place::from_degrees(41.7147, -72.7272)?;
    let _number = positions.add(StoredPosition::new(StoredText::new("NEWINGTON")?, place))?;
    positions.store(memory)?;

    let mut channels = Channels::read(memory)?;
    let record = CatMemoryChannelRecord::from_channel(plain(145_500_000)?, false);
    channels.set(MemoryChannelAddress::regular(5)?, &record)?;
    channels.store(memory)?;

    let mut codes = DtmfMemories::read(memory)?;
    codes.set_dtmf(DtmfChannel::new(0)?, DtmfEntry::new("HOME", "123ABD*#")?);
    codes.store(memory)?;

    memory.change_settings([
        Setting::Beep.to("Off")?,
        Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
        Setting::AprsMyCallsign.to("N0CALL-9")?,
    ])?;
    Ok(())
}

/// The regions of a standard backup and of `parts`.
fn regions_with(parts: &[MemoryPart]) -> Vec<Region> {
    let mut all = regions::menu_regions();
    all.extend(parts.iter().flat_map(|part| part.regions()));
    all
}

/// The first addresses at which two memories differ, among `regions`.
fn changed_in(
    before: &Configuration,
    after: &Configuration,
    regions: &[Region],
) -> Result<Vec<String>, Failure> {
    let mut changed = Vec::new();
    for region in regions {
        let bytes = before.bytes(*region)?.iter().zip(after.bytes(*region)?);
        let differ = (region.start()..).zip(bytes);
        let differ = differ.filter(|(_, (before, after))| before != after);
        changed.extend(differ.map(|(address, _)| format!("{address:x}")).take(8));
    }
    Ok(changed)
}

/// What a backup holds of the lists comes back into a radio that lost them, one
/// start-up picture included.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_part_is_put_back() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let parts = [
        MemoryPart::AccessPoints,
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::StartupPicture(Profile::Pm2),
    ];
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let picture = MemoryPart::StartupPicture(Profile::Pm2).regions();
    let first = *picture.first().ok_or("a picture")?;
    let _report = radio
        .change_memory_with(file("new"), &parts, move |memory| {
            fill(memory)?;
            memory.bytes_mut(first)?.fill(0x5A);
            Ok(())
        })
        .await?;
    let held = radio.back_up_with(file("held"), &parts).await?;
    assert_eq!(held.parts(), parts);

    let _report = radio
        .change_memory_with(file("filled"), &parts, move |memory| {
            let mut networks = AccessPointList::read(memory)?;
            networks.clear(6)?;
            networks.store(memory)?;
            let mut devices = PairedDeviceList::read(memory)?;
            let _device = devices.remove(0);
            devices.store(memory)?;
            PositionMemory::default().store(memory)?;
            let mut channels = Channels::read(memory)?;
            channels.clear(MemoryChannelAddress::regular(5)?);
            channels.store(memory)?;
            memory.bytes_mut(first)?.fill(0);
            Ok(())
        })
        .await?;
    let _report = radio
        .restore_with(file("emptied"), file("held"), &parts)
        .await?;
    let restored = radio.read_memory(&regions_with(&parts)).await?;
    let changed = changed_in(&held, &restored, &regions_with(&parts))?;
    assert_eq!(changed, Vec::<String>::new(), "as before");
    Ok(())
}

/// The recorded voice messages are not in a backup, and their list stays with them.
/// The D-STAR data mode is no matter of a restore either.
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

/// Everything that a reset erases is in the file that was saved before, and
/// comes back from there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_reset_is_taken_back_with_its_backup() -> TestResult {
    let files = tempfile::tempdir()?;
    for (kind, erased) in [
        (ResetKind::Vfo, [false; 4]),
        (ResetKind::Partial, [true, true, false, false]),
        (ResetKind::Full, [true; 4]),
    ] {
        let is_full = kind == ResetKind::Full;
        let file = |name: &str| files.path().join(format!("{kind}, {name}"));
        let emulated = switch_on()?;
        let mut radio = find_radio(&emulated).await?;
        let _report = radio.change_memory_with(file("new"), &LISTS, fill).await?;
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
        let lists = radio.read_memory(&regions_with(&LISTS)).await?;

        let held = radio.reset(file("held"), kind).await?;
        let band = radio.read_status().await?;
        let frequency = band.band(Band::A).frequency().as_hz();
        assert_ne!(frequency, TUNED, "{kind}: the VFO is reset");
        let after = radio.read_memory(&regions_with(&LISTS)).await?;
        for (part, erased) in LISTS.into_iter().zip(erased) {
            let changed = changed_in(&lists, &after, &part.regions())?;
            assert_eq!(!changed.is_empty(), erased, "{kind}: {part}: {changed:?}");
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
        let _report = radio
            .restore_with(file("reset"), file("held"), parts)
            .await?;
        let restored = radio.read_memory(&regions_with(&LISTS)).await?;
        let changed = changed_in(&lists, &restored, &regions_with(&LISTS))?;
        assert_eq!(changed, Vec::<String>::new(), "{kind}: as before");
    }
    Ok(())
}
