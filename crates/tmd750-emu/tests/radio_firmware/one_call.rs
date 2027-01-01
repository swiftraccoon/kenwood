//! What a call of [`TmD750`] does besides its task: how it ends early, what it
//! does in the modes that take a port, which parts of the memory it saves and
//! puts back, and how it waits for a radio that starts again.

use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, Written};
use kenwood_tmd750::transport::{
    Endpoint, Interface, KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID,
};
use kenwood_tmd750::types::{
    Address, BandControl, DvGatewayMode, Frequency, MemoryChannelAddress, Region, ResetKind,
    SelectableTncMode,
};
use kenwood_tmd750::{Band, Change, Channels, Configuration, MemoryPart, Profile, Setting, TmD750};
use kenwood_transport::{Transport, TransportError};
use tmd750_emu::radio::{Direction, EmulatedHost, EmulatedRadio, Fault, Port};

use super::support::{
    Failure, Findings, Numbered, PORTS_VANISH, TestResult, change_settings, connect, differences,
    find_radio, gps_receiver, packet, paired, read_memory, received, switch_on, write_memory,
};
use crate::checks::one_call::{self, LAST_MENU_ITEM, changed_in, regions_with};
use crate::checks::{lists, programs, tasks};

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
    a_damaged_file_is_restored,
    a_file_for_the_card_is_complete,
    a_long_call_turns_wlan_off,
    a_profile_is_copied,
    a_profile_is_reset,
    a_radio_that_starts_is_waited_for,
    a_signal_stops_a_call,
    a_slow_display_does_not_end_a_call,
    settings_are_changed_in_direct_mode,
    the_panel_takes_no_clock_setting_back,
    wlan_is_turned_off_and_on,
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

/// Another program has the radio transmit, which programming mode would not
/// end. The call gives up, and leaves the radio as it is. In Direct Mode band B
/// transmits like in any other mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_does_not_disturb_a_long_transmission() -> TestResult {
    let files = tempfile::tempdir()?;
    for (gateway, control, ptt) in [
        ("Off", Band::A, Band::A),
        ("Off", Band::A, Band::B),
        ("Off", Band::B, Band::A),
        ("Off", Band::B, Band::B),
        ("Direct Mode", Band::A, Band::B),
        ("Direct Mode", Band::B, Band::B),
    ] {
        let what = format!("DV Gateway {gateway}, control band {control}, PTT band {ptt}");
        let backup = files.path().join(format!("{what}.d750"));
        let emulated = switch_on()?;
        change_settings(&emulated, [Setting::DvGatewayMode.to(gateway)?]).await?;
        let mut radio = find_radio(&emulated).await?;
        let mut other = connect(&emulated, Port::Bluetooth).await?;
        other.set_band_control(BandControl { control, ptt }).await?;
        other.transmit(ptt).await?;
        let starts = emulated.starts()?;

        let changes = [Setting::VoxGain.to("7")?, Setting::Beep.to("Off")?];
        for (change, reason) in changes.iter().zip([
            "VG answered N: the radio transmits, scans, does not show the band, or is in a mode \
             that does not have this; nothing was changed",
            "the radio goes on transmitting, so programming mode was not begun; nothing was \
             changed; end the transmission and try again",
        ]) {
            let refused = radio.change_settings(&backup, [change.clone()]).await;
            let refused = refused.err().ok_or("the radio transmits")?;
            assert_eq!(refused.to_string(), reason, "{what}");
            assert_eq!(refused.written(), Written::Nothing, "{what}: {refused}");
        }
        assert!(emulated.is_transmitting()?, "{what}: it goes on");
        assert_eq!(emulated.starts()?, starts, "{what}: no programming mode");

        other.receive().await?;
        assert!(!emulated.is_transmitting()?, "{what}: it receives");
        drop(other);
        let report = radio.change_settings(&backup, changes).await?;
        assert_eq!(report.changed().len(), 2, "{what}: {report}");
    }
    Ok(())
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

/// The firmware takes the control band and the PTT band from the memory when it
/// starts.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_becomes_a_modem_whatever_it_shows() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let mut findings = Findings::default();
    one_call::the_radio_becomes_a_modem(&mut radio, files.path(), &mut findings).await?;
    drop(radio);
    let differences = differences(&before, &read_memory(&emulated).await?)?;
    findings.holds(differences.is_empty(), format!("changed: {differences:?}"));
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn two_programs_use_the_radio() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let mut other = find_radio(&emulated).await?;
    let mut findings = Findings::default();
    programs::two_programs_use_the_radio(&mut radio, &mut other, files.path(), &mut findings)
        .await?;
    findings.conclude()
}

/// Each program sends the lines once.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_line_of_another_program_changes_no_answer() -> TestResult {
    let emulated = switch_on()?;
    let mut main_unit = BothPorts::main_unit_of(&emulated).await?;
    let mut panel = find_radio(&emulated).await?;
    let mut findings = Findings::default();
    programs::a_line_of_another_program_changes_no_answer(
        &mut main_unit,
        &mut panel,
        &mut findings,
    )
    .await?;
    programs::a_line_of_another_program_changes_no_answer(
        &mut panel,
        &mut main_unit,
        &mut findings,
    )
    .await?;
    findings.conclude()
}

/// The modem is at the panel's port.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_port_of_a_modem_is_named() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let mut other = find_radio(&emulated).await?;
    let mut findings = Findings::default();
    programs::the_port_of_a_modem_is_named(&mut radio, &mut other, files.path(), &mut findings)
        .await?;
    findings.conclude()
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

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_position_is_read_at_the_other_port() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let mut findings = Findings::default();
    let there = Interface::PanelUsb;
    let fix = tokio::select! {
        ended = gps_receiver(&emulated) => return Err(format!("{ended:?}").into()),
        fix = tasks::position_from(there, &mut radio, files.path(), &mut findings) => fix?,
    };
    let fix = fix.ok_or("no fix")?;
    assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
    findings.conclude()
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

/// The radio starts with `0xFFFF` as the menu item that was selected last in
/// `profiles`. No change of the library can have that number, so the pages are
/// made here.
async fn start_without_a_last_item(
    emulated: &EmulatedRadio,
    held: &Configuration,
    profiles: impl IntoIterator<Item = Profile>,
) -> TestResult {
    let mut damaged = held.clone();
    let mut pages = Vec::new();
    for profile in profiles {
        let start = LAST_MENU_ITEM.start() + profile.offset();
        damaged
            .bytes_mut(Region::new(start, start + 2)?)?
            .fill(0xFF);
        let page = regions::writable_page_for(Address::new(start)?).ok_or("no such page")?;
        let (old, new) = (held.bytes(page.region())?, damaged.bytes(page.region())?);
        pages.push(PageReplacement::new(page, old, new)?);
    }
    let _memory = write_memory(emulated, &pages).await?;
    Ok(())
}

/// Why the library writes no `0xFFFF` as the menu item that was selected last:
/// with it in the profile in use, a radio that starts does what the command for
/// a partial reset does. In the other profiles the number does nothing.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_damaged_number_makes_a_partial_reset() -> TestResult {
    let files = tempfile::tempdir()?;
    let everything = regions_with(&LISTS);
    let mut memories = Vec::new();
    for name in ["the command", "the number"] {
        let emulated = switch_on()?;
        let mut radio = find_radio(&emulated).await?;
        let _report = radio
            .change_memory_with(files.path().join(name), &LISTS, lists::fill)
            .await?;
        let filled = radio.read_memory(&everything).await?;
        memories.push((emulated, radio, filled));
    }
    let [
        (_emulated, by_command, before),
        (emulated, by_number, filled),
    ] = memories.as_mut_slice()
    else {
        return Err("two radios were filled".into());
    };
    assert_eq!(
        changed_in(before, filled, &everything)?,
        Vec::<String>::new(),
        "two radios with the same memory"
    );

    let others = Profile::ALL.into_iter().skip(1);
    start_without_a_last_item(emulated, filled, others).await?;
    let untouched = by_number.read_memory(&everything).await?;
    assert_eq!(
        changed_in(filled, &untouched, &everything)?,
        Vec::<String>::new(),
        "PM Off is in use, and the number is in the others"
    );

    start_without_a_last_item(emulated, &untouched, [Profile::PmOff]).await?;
    let after_the_number = by_number.read_memory(&everything).await?;
    let held = files.path().join("held");
    let _backup = by_command.reset(held, ResetKind::Partial).await?;
    let after_the_command = by_command.read_memory(&everything).await?;
    assert_ne!(
        changed_in(filled, &after_the_number, &everything)?,
        Vec::<String>::new(),
        "the radio is reset"
    );
    assert_eq!(
        changed_in(&after_the_command, &after_the_number, &everything)?,
        Vec::<String>::new(),
        "as after the command"
    );
    Ok(())
}
