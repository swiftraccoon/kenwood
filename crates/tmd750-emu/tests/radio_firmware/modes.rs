//! The modes that a setting turns on, and which ports take commands in them.

use std::fmt::Debug;
use std::time::Duration;

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, CurrentMemorySelector, DvGatewayMode, Frequency,
    MemoryChannelAddress, PowerLevel, SelectableMode, SquelchLevel, StepCount, StepDirection,
    TuningMode,
};
use kenwood_tmd750::{Band, Error, Radio, Setting, TmD750};
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port};
use tokio::time::{sleep, timeout};

use crate::checks::commands::{self, BANDS};
use crate::checks::random::settled;
use crate::checks::tuning::fm;
use crate::engine::{ON_BAND_A, SHORT, terminal_mode};
use crate::one_call::BothPorts;
use crate::settings::prepared_radio;
use crate::support::{
    Failure, Findings, PORTS_VANISH, TestResult, change_settings, connect, find_radio, paired,
    read_memory, switch_off_and_on, switch_on,
};

/// Each port, and the interface that it is.
const PORTS: [(Port, Interface); 2] = [
    (Port::PanelUsb, Interface::PanelUsb),
    (Port::Bluetooth, Interface::Bluetooth),
];

/// Whether a port of the radio takes commands.
async fn takes_commands(emulated: &EmulatedRadio, port: Port) -> Result<bool, Failure> {
    let mut radio = Radio::new(emulated.connect(port).await?);
    match radio.identify().await {
        Ok(_identity) => Ok(true),
        Err(Error::Timeout { .. }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Compare what [`port_taken_by`](kenwood_tmd750::Settings::port_taken_by) says
/// about both ports with what the radio does.
pub(crate) async fn check_ports(emulated: &EmulatedRadio, what: &str) -> TestResult {
    let settings = find_radio(emulated).await?.read_settings().await?;
    // The emulated radio takes commands there also while the menu says Off.
    let plan = settings.plan([Setting::Bluetooth.to("On")?])?;
    for (port, interface) in PORTS {
        let expected = plan.after().port_taken_by(interface);
        let found = takes_commands(emulated, port).await?;
        assert_eq!(
            found,
            expected.is_none(),
            "{what}, {interface}: {expected:?}"
        );
    }
    Ok(())
}

/// The mode exchanges D-STAR calls with the network by itself.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn direct_mode_takes_no_port() -> TestResult {
    let emulated = switch_on()?;
    check_ports(&emulated, "at first").await?;
    change_settings(&emulated, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let gateway = connect(&emulated, Port::PanelUsb)
        .await?
        .get_dv_gateway_mode()
        .await?;
    assert_eq!(gateway, DvGatewayMode::Direct);
    check_ports(&emulated, "Direct Mode").await
}

/// A locked radio takes no key, but every command, except a step up or down
/// while the frequency is locked.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_locked_radio_takes_commands_but_no_keys() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    for (lock, frequency_lock, after_the_key) in [
        ("Off", "On", TuningMode::Call),
        ("On", "On", TuningMode::Vfo),
        ("On", "Off", TuningMode::Vfo),
    ] {
        let changes = [
            Setting::KeyLock.to(lock)?,
            Setting::KeyLockFrequency.to(frequency_lock)?,
        ];
        change_settings(&emulated, changes).await?;
        let what = format!("the key lock {lock}, that of the frequency {frequency_lock}");
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        commands::each_band_takes_every_value(&mut radio, &mut findings).await?;
        radio.set_band_control(ON_BAND_A).await?;
        let _record = radio.tune(Band::A, &fm(146_520_000)?).await?;
        let stepped = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
        let is_locked = (lock, frequency_lock) == ("On", "On");
        findings.holds(
            matches!(stepped, Err(Error::StepNotApplied { .. })) == is_locked,
            format!("{what}: {stepped:?}"),
        );
        let _done = findings.value(&what, radio.transmit_for(Band::A, SHORT).await);

        emulated
            .hold_key(Key::Call, Duration::from_millis(100))
            .await?;
        sleep(Duration::from_millis(300)).await;
        let mode = radio.get_tuning_mode(Band::A).await;
        findings.equal(&what, mode, &after_the_key);
    }
    findings.conclude()
}

/// Check that the radio itself has refused a command.
fn refused<T: Debug>(findings: &mut Findings, what: &str, result: &Result<T, Error>) {
    let is_refused = matches!(
        result,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    );
    findings.holds(is_refused, format!("{what}: {result:?}"));
}

/// Check that a program can read the bands and the channels, but not change
/// them.
async fn check_nothing_changes(
    radio: &mut Radio<Connection>,
    what: &str,
    findings: &mut Findings,
) -> TestResult {
    let (channel, tuning) = (MemoryChannelAddress::regular(21)?, fm(145_500_000)?);
    let before = radio.read_status().await?;
    for band in BANDS {
        let what = format!("{what}, band {band}");
        let _record = findings.value(&what, radio.get_channel_record(band).await);
        refused(findings, &what, &radio.tune(band, &tuning).await);
        let changed = radio.set_frequency(band, tuning.frequency).await;
        refused(findings, &what, &changed);
        let changed = radio.set_tuning_mode(band, TuningMode::Vfo).await;
        refused(findings, &what, &changed);
        let changed = radio.set_operating_mode(band, SelectableMode::Fm).await;
        refused(findings, &what, &changed);
        let changed = radio.set_power_level(band, PowerLevel::Low).await;
        refused(findings, &what, &changed);
        let changed = radio.set_attenuator(band, true).await;
        refused(findings, &what, &changed);
    }
    let written = radio.write_memory_channel(channel, tuning).await;
    refused(findings, what, &written);
    let cleared = radio.clear_memory_channel(channel).await;
    refused(findings, what, &cleared);
    findings.equal(what, radio.get_memory_channel(channel).await, &None);
    let after = radio.read_status().await.map(|status| settled(&status));
    findings.equal(what, after, &settled(&before));
    Ok(())
}

/// The radio refuses to tune its bands and to change its channels while the DV
/// Gateway is on. The mode goes on, and everything can be read.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_dv_gateway_refuses_changes_of_bands_and_channels() -> TestResult {
    const ON_BAND_B: BandControl = BandControl {
        control: Band::B,
        ptt: Band::B,
    };

    let direct = switch_on()?;
    change_settings(&direct, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let terminal = terminal_mode().await?;
    let mut findings = Findings::default();
    for (emulated, gateway) in [
        (direct, DvGatewayMode::Direct),
        (terminal, DvGatewayMode::Terminal),
    ] {
        let mut radio = connect(&emulated, Port::Bluetooth).await?;
        let before = radio.read_status().await?;
        assert_eq!(before.gateway(), gateway);
        let what = format!("{gateway:?}");
        check_nothing_changes(&mut radio, &what, &mut findings).await?;
        for band in BANDS {
            let changed = radio.set_squelch(band, SquelchLevel::new(3)?).await;
            refused(&mut findings, &what, &changed);
        }
        refused(&mut findings, &what, &radio.transmit(Band::A).await);
        let after = radio.read_status().await.map(|status| settled(&status));
        findings.equal(&what, after, &settled(&before));

        // Band B goes on to be tuned step by step, and to transmit.
        let _done = findings.value(&what, radio.set_band_control(ON_BAND_B).await);
        let stepped = radio.step(Band::B, StepDirection::Up, StepCount::ONE).await;
        let _done = findings.value(&what, stepped);
        let _done = findings.value(&what, radio.transmit_for(Band::B, SHORT).await);
        findings.equal(&what, radio.get_dv_gateway_mode().await, &gateway);
    }
    findings.conclude()
}

/// While the DV Gateway is on, the radio hides its band only when the control
/// band changes, and does not show it again until it is switched off.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_band_of_the_dv_gateway_stays_hidden_until_a_restart() -> TestResult {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::DvGatewayMode.to("Direct Mode")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let on_band_b = BandControl {
        control: Band::B,
        ..ON_BAND_A
    };
    let mut findings = Findings::default();
    radio.set_band_control(on_band_b).await?;
    let hidden = radio.set_band_display(BandDisplay::Single).await;
    findings.refused("band B alone", hidden);
    for display in [BandDisplay::Single, BandDisplay::Dual, BandDisplay::Single] {
        radio.set_band_control(ON_BAND_A).await?;
        let shown = radio.set_band_display(display).await;
        let _done = findings.value(format!("{display:?} with band A"), shown);
    }
    radio.set_band_control(on_band_b).await?;
    let shown = radio.set_band_display(BandDisplay::Dual).await;
    findings.refused("both bands", shown);
    findings.refused("band A", radio.set_band_control(ON_BAND_A).await);
    drop(radio);

    let emulated = switch_off_and_on(emulated)?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let display = radio.get_band_display().await;
    findings.equal("after a restart", display, &BandDisplay::Single);
    let _done = findings.value("band A", radio.set_band_control(ON_BAND_A).await);
    let shown = radio.set_band_display(BandDisplay::Dual).await;
    let _done = findings.value("both bands", shown);
    findings.conclude()
}

/// Wait until band B is on the priority channel, or no longer on it.
async fn band_b_goes(radio: &mut Radio<Connection>, to_priority: bool) -> TestResult {
    let priority = CurrentMemorySelector::Address(MemoryChannelAddress::Priority);
    let gone = async {
        while (radio.get_current_channel(Band::B).await? == Some(priority)) != to_priority {
            sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    };
    timeout(Duration::from_secs(10), gone).await?
}

/// Priority Scan takes band B to the channel Pri while that is busy. Until it
/// is back, the radio refuses to change either band.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_busy_priority_channel_refuses_changes_of_both_bands() -> TestResult {
    let (emulated, _settings) = prepared_radio().await?;
    change_settings(&emulated, [Setting::PriorityScan.to("On")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio
        .set_frequency(Band::B, Frequency::new(446_000_000)?)
        .await?;
    let before = radio.read_status().await?;
    let mut findings = Findings::default();

    // An open squelch makes every channel busy.
    radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
    band_b_goes(&mut radio, true).await?;
    let on_priority = radio.read_status().await?;
    assert_eq!(on_priority.control_band(), Band::B, "the control band");
    check_nothing_changes(&mut radio, "on Pri", &mut findings).await?;

    radio
        .set_squelch(Band::B, before.band(Band::B).squelch())
        .await?;
    band_b_goes(&mut radio, false).await?;
    let after = radio.read_status().await.map(|status| settled(&status));
    findings.equal("afterwards", after, &settled(&before));
    for band in BANDS {
        let changed = radio.set_operating_mode(band, SelectableMode::Nfm).await;
        let _done = findings.value(format!("afterwards, band {band}"), changed);
    }

    // Band B loses its frequency when the radio starts again meanwhile.
    radio.set_squelch(Band::B, SquelchLevel::OPEN).await?;
    band_b_goes(&mut radio, true).await?;
    drop(radio);
    let _memory = read_memory(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let found = radio.get_frequency(Band::B).await;
    let lowest = Frequency::new(440_000_000)?;
    findings.equal("after programming mode", found, &lowest);
    findings.conclude()
}

/// A program that was stopped leaves Terminal Mode on. The next one turns it
/// off with one setting.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_program_turns_terminal_mode_off() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut stopped = BothPorts::main_unit_of(&emulated).await?;
    let (modem, _report) = stopped.start_terminal(files.path().join("old")).await?;
    drop((modem, stopped));
    assert!(
        !takes_commands(&emulated, Port::PanelUsb).await?,
        "a modem is there"
    );

    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let off = Setting::DvGatewayMode.to("Off")?;
    let report = radio
        .change_settings(files.path().join("modem"), [off])
        .await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    assert_eq!(changed, [Setting::DvGatewayMode], "{report}");
    assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
    drop(radio);
    assert!(
        takes_commands(&emulated, Port::PanelUsb).await?,
        "the modem is gone"
    );
    Ok(())
}

/// In DV Data Mode the radio sends what a computer writes to the port of
/// Menu 985. This radio has no callsign, without which it sends nothing.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_data_mode_takes_the_port_of_menu_985_in_dv() -> TestResult {
    let emulated = switch_on()?;
    let changes = [
        Setting::DvInterface.to("Bluetooth")?,
        Setting::DvDataMode.to("On")?.allow_transmit(),
    ];
    change_settings(&emulated, changes).await?;
    for (mode, is_taken) in [
        (SelectableMode::Fm, false),
        (SelectableMode::Dv, true),
        (SelectableMode::Fm, false),
    ] {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_operating_mode(Band::A, mode).await?;
        drop(radio);
        for (port, interface) in PORTS {
            let expected = !(is_taken && port == Port::Bluetooth);
            let found = takes_commands(&emulated, port).await?;
            assert_eq!(found, expected, "{mode:?}, {interface}");
        }
    }
    Ok(())
}

/// A file from a time when DV Data Mode was on does not turn it on again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_restored_file_never_turns_the_data_mode_on() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let mut radio = find_radio(&switch_on()?).await?;
    let on = Setting::DvDataMode.to("On")?.allow_transmit();
    let beep = Setting::Beep.to("Off")?;
    let report = radio.change_settings(file("new.d750"), [on, beep]).await?;
    let _held = radio.back_up(file("on.d750")).await?;
    let _undone = radio
        .change_settings(file("before.d750"), report.undo())
        .await?;

    let report = radio.restore(file("off.d750"), file("on.d750")).await?;
    let kept = report.kept().iter().map(Difference::setting);
    assert!(
        kept.into_iter().any(|kept| kept == Setting::DvDataMode),
        "{report}"
    );
    let settings = radio.read_settings().await?;
    assert!(settings.get(Setting::DvDataMode).is_off(), "the mode");
    assert!(settings.get(Setting::Beep).is_off(), "the rest");
    Ok(())
}

/// With Mass Storage in Menu 980 the radio is a drive at its USB ports. Over
/// Bluetooth it takes commands, also the one that ends this.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn mass_storage_is_ended_over_bluetooth() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let drive = Setting::UsbFunction.to("Mass Storage")?.allow_disconnect();
    change_settings(&emulated, [drive]).await?;
    // The call has not waited for the radio, which starts again.
    sleep(PORTS_VANISH).await;
    drop(emulated.connect(Port::Bluetooth).await?);

    let mut radio = TmD750::with_host(emulated.host(), paired()?);
    let ports = Setting::UsbFunction.to("COM+AF In/Out")?;
    let report = radio
        .change_settings(files.path().join("drive.d750"), [ports])
        .await?;
    assert_eq!(report.changed().len(), 1, "{report}");
    drop(radio);
    let mut radio = find_radio(&emulated).await?;
    let function = radio.read_setting(Setting::UsbFunction).await?;
    assert_eq!(function, "COM+AF In/Out");
    Ok(())
}
