//! Changes that can take a port from the computer, and what `apply` expects of
//! the radio after them.

use kenwood_tmd750::transport::TMD750_PANEL_PID;
use kenwood_tmd750::types::DvGatewayMode;

use super::*;

/// The numbers of the ports in Menus 984 to 986.
const MAIN_UNIT: u8 = 0;
const PANEL: u8 = 1;

/// A radio with DV Gateway Mode at `gateway` in PM Off, the profile in use. The
/// mode is Terminal in PM1. In both it has its modem at the panel, and the data
/// of DV and DR mode and the packets of KISS mode at the main unit.
fn radio(directory: &Path, gateway: DvGatewayMode) -> Result<String, TestError> {
    let [off, first] = [Some(Profile::PmOff), Some(Profile::Pm1)];
    let mode = MenuFieldId::DV_DV_GATEWAY_MODE_DV_GATEWAY;
    let report = backup(
        directory,
        &[
            (mode, off, gateway.into()),
            (mode, first, DvGatewayMode::Terminal.into()),
            (MenuFieldId::RADIO_DV_GATEWAY_INTERFACE, off, PANEL),
            (MenuFieldId::RADIO_DV_GATEWAY_INTERFACE, first, PANEL),
            (MenuFieldId::RADIO_DIGITAL_MODE_INTERFACE, off, MAIN_UNIT),
            (MenuFieldId::RADIO_DIGITAL_MODE_INTERFACE, first, MAIN_UNIT),
            (MenuFieldId::RADIO_KISS_MODE_INTERFACE, off, MAIN_UNIT),
            (MenuFieldId::RADIO_KISS_MODE_INTERFACE, first, MAIN_UNIT),
        ],
    )?;
    Ok(report.display().to_string())
}

/// How `apply` with `arguments` expects the radio at the port `interface`, or
/// why it refuses them.
fn expected(
    report: &str,
    interface: Interface,
    arguments: &[&str],
) -> Result<Result<Afterwards, String>, TestError> {
    let arguments = [&["preview", "--backup", report], arguments].concat();
    let SettingsCommand::Preview(selection) = request(&arguments)?.command else {
        return Err("not a preview".into());
    };
    let snapshot = Snapshot::load_for_usb_write(&selection.backup)?;
    let changes = selection.changes()?;
    let allowed = selection.allow_disconnect;
    Ok(
        match Write::new(snapshot, &changes, Some(interface), allowed) {
            Ok(write) => Ok(write.pages().afterwards),
            Err(refused) => Err(refused.to_string()),
        },
    )
}

#[test]
fn a_port_is_taken_only_when_that_is_allowed() -> TestResult {
    let by = |setting| Ok(Afterwards::PortTaken(setting));
    let mode = |mode| Ok(Afterwards::Mode(mode));
    let refused = |text: &str| Err(text.to_owned());
    let terminal = &["--allow-disconnect", "650=Terminal Mode"][..];
    let recall = &[
        "--allow-disconnect",
        "--allow-transmit",
        "ActiveProfile=PM1",
    ][..];
    let data = &["--allow-transmit", "DV Data Mode=On"][..];
    let data_allowed = &["--allow-transmit", "--allow-disconnect", "DV Data Mode=On"][..];
    let kiss = &["--allow-transmit", "TNC Mode=KISS"][..];
    let kiss_allowed = &["--allow-transmit", "--allow-disconnect", "TNC Mode=KISS"][..];
    let [main_unit, panel] = [Interface::MainUnitUsb, Interface::PanelUsb];
    let directory = tempfile::tempdir()?;
    let off = radio(directory.path(), DvGatewayMode::Off)?;
    for (interface, arguments, wanted) in [
        (panel, &["921=3"][..], Ok(Afterwards::SameMode)),
        (panel, &["650=Direct Mode"], mode(DvGatewayMode::Direct)),
        (panel, terminal, by(Setting::DvGatewayMode)),
        (main_unit, terminal, mode(DvGatewayMode::Terminal)),
        (panel, recall, by(Setting::DvGatewayMode)),
        (main_unit, recall, mode(DvGatewayMode::Terminal)),
        (
            main_unit,
            &["--allow-disconnect", "980=Mass Storage"],
            by(Setting::UsbFunction),
        ),
        (panel, data, Ok(Afterwards::SameMode)),
        (main_unit, data_allowed, by(Setting::DvDataMode)),
        (panel, kiss, Ok(Afterwards::SameMode)),
        (main_unit, kiss_allowed, by(Setting::TncMode)),
        (
            main_unit,
            data,
            refused(
                "DV Data Mode: with On the port in use can stop taking commands; \
                 --allow-disconnect accepts that",
            ),
        ),
        (
            main_unit,
            kiss,
            refused(
                "TNC Mode: with KISS the port in use can stop taking commands; \
                 --allow-disconnect accepts that",
            ),
        ),
    ] {
        let found = expected(&off, interface, arguments)?;
        assert_eq!(found, wanted, "{interface}: {arguments:?}");
    }
    Ok(())
}

/// The commands go to the main unit then.
#[test]
fn terminal_mode_is_turned_off_at_the_other_port() -> TestResult {
    let directory = tempfile::tempdir()?;
    let terminal = radio(directory.path(), DvGatewayMode::Terminal)?;
    for (arguments, wanted) in [
        (&["650=Off"][..], Afterwards::Mode(DvGatewayMode::Off)),
        (&["921=3"], Afterwards::SameMode),
    ] {
        assert_eq!(
            expected(&terminal, Interface::MainUnitUsb, arguments)?,
            Ok(wanted)
        );
    }
    Ok(())
}

#[test]
fn the_plan_names_the_ports_that_take_no_commands() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = radio(directory.path(), DvGatewayMode::Off)?;
    let lines = |report: &str, arguments: &[&str]| {
        let arguments = [&["preview", "--backup", report], arguments].concat();
        let lines = printed(&arguments)?;
        let ports = lines
            .into_iter()
            .filter(|line| line.contains("takes no commands"));
        Ok::<Vec<String>, TestError>(ports.collect())
    };
    let terminal = ["--allow-disconnect", "650=Terminal Mode"];
    assert_eq!(
        lines(&report, &terminal)?,
        [
            "With Menu 650 DV Gateway Mode at Terminal Mode the radio takes no commands at the \
             USB port of the operation panel."
        ]
    );
    assert_eq!(
        lines(&report, &[&terminal[..], &["986=Bluetooth"]].concat())?,
        [
            "With Menu 650 DV Gateway Mode at Terminal Mode the radio takes no commands over \
             Bluetooth."
        ]
    );
    assert_eq!(
        lines(&report, &["--allow-disconnect", "980=Mass Storage"])?,
        [
            "With Menu 980 USB Function at Mass Storage the radio takes no commands at the USB \
             port of the main unit.",
            "With Menu 980 USB Function at Mass Storage the radio takes no commands at the USB \
             port of the operation panel.",
        ]
    );
    assert_eq!(lines(&report, &["650=Direct Mode"])?, Vec::<String>::new());
    let other = tempfile::tempdir()?;
    let modem = radio(other.path(), DvGatewayMode::Terminal)?;
    let none = lines(&modem, &["921=3"])?;
    assert_eq!(none, Vec::<String>::new(), "the panel takes none before");
    let everything = [
        "preview",
        "--backup",
        &report,
        "--allow-disconnect",
        "650=Terminal Mode",
    ];
    let transmits = printed(&everything)?
        .into_iter()
        .find(|line| line.contains("transmit"));
    assert_eq!(transmits, None, "nothing goes over the air");
    Ok(())
}

/// The port of the run decides, before anything is opened.
#[tokio::test]
async fn apply_refuses_to_lose_its_own_port() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = radio(directory.path(), DvGatewayMode::Off)?;
    let output = directory.path().join("settings-01");
    let captures = output.display().to_string();
    let request = request(&[
        "apply",
        "--apply",
        "--backup",
        &report,
        "--output",
        &captures,
        "--allow-transmit",
        "DV Data Mode=On",
        "985=USB (Panel)",
    ])?;
    let endpoint = SerialCandidate {
        path: "/dev/cu.no-such-radio".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    };
    let outcome = run_selected(&endpoint, DEFAULT_BAUD, &request).await;
    let wanted = if cfg!(unix) {
        "DV Data Mode: with On the port in use can stop taking commands; --allow-disconnect \
         accepts that"
    } else {
        "settings updates require Unix private files and directory synchronization"
    };
    assert_eq!(
        outcome.map_err(|error| error.to_string()),
        Err(wanted.to_owned())
    );
    assert!(!output.exists(), "nothing was started");
    Ok(())
}
