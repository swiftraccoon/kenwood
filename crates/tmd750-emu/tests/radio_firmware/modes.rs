//! The modes that a setting turns on, and which ports take commands in them.

use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::SelectableMode;
use kenwood_tmd750::{Band, DvGatewayMode, Error, Radio, Setting, TmD750};
use tmd750_emu::radio::{EmulatedRadio, Port};

use crate::one_call::BothPorts;
use crate::support::{
    Failure, PORTS_VANISH, TestResult, change_settings, connect, find_radio, paired, switch_on,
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

/// Compare what [`port_taken_by`](kenwood_tmd750::Settings::port_taken_by) says about
/// both ports with what the radio does.
async fn check_ports(emulated: &EmulatedRadio, what: &str) -> TestResult {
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

/// A program that was stopped leaves Terminal Mode on. The next one turns it off with
/// one setting.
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

/// In DV Data Mode the radio sends what a computer writes to the port of Menu 985. This
/// radio has no callsign, without which it sends nothing.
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

/// With Mass Storage in Menu 980 the radio is a drive at its USB ports. Over Bluetooth
/// it takes commands, also the one that ends this.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn mass_storage_is_ended_over_bluetooth() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let drive = Setting::UsbFunction.to("Mass Storage")?.allow_disconnect();
    change_settings(&emulated, [drive]).await?;
    // The call has not waited for the radio, which starts again.
    tokio::time::sleep(PORTS_VANISH).await;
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
