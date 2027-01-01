//! Terminal Mode in one call.

use kenwood_transport::Transport;
use mmdvm::probe::{ProbeError, probe_version};

use super::dstar_data::{NO_OTHER_PORT, commands, set_to_dv};
use super::ports::two_radios_with_one_cable_each;
use super::*;
use crate::radio::readiness::{READINESS_BUDGET, SETTLE_QUIET};
use crate::settings::ChangeReport;
use crate::settings::fixture::with_one_band;
use crate::tm_d750::simulator::MAIN_UNIT_IS_BACK;
use crate::types::DvGatewayMode;

mod run;

/// What the modem says it is.
pub(super) async fn version(modem: &mut impl Transport) -> Result<String, ProbeError> {
    let version = probe_version(modem, Duration::from_secs(1)).await?;
    Ok(version.description().to_owned())
}

/// The settings that a call has changed, and their new values.
pub(super) fn changed(report: &ChangeReport) -> Vec<(Setting, String)> {
    let changed = report.changed().iter();
    changed
        .map(|difference| (difference.setting(), difference.after().to_string()))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn the_other_port_becomes_a_modem_and_is_a_port_again() -> TestResult {
    let folder = Folder::new()?;
    let mode = || (Setting::DvGatewayMode, "Terminal Mode".to_owned());
    let port_of_mode = || (Setting::DvGatewayInterface, "USB (Main Unit)".to_owned());
    for (number, commands, modem_port, changes) in [
        (0, MAIN_UNIT, PANEL, vec![mode()]),
        (1, PANEL, MAIN_UNIT, vec![port_of_mode(), mode()]),
    ] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let mut radio = TmD750::at_with(both()?, commands)?;
        let original = memory(&radio);
        let (mut modem, report) = radio.start_terminal(file("before")).await?;
        assert_eq!(changed(&report), changes, "{report}");
        assert_eq!(report.backup_file(), Some(file("before").as_path()));
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "{commands}");

        // The other port takes commands while the modem is in use.
        let status = radio.read_status().await?;
        assert_eq!(status.gateway(), DvGatewayMode::Terminal);
        assert_eq!(radio.endpoint().name(), commands);
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "{commands}");

        // Programming mode needs both ports.
        let error = failed(radio.change_settings(file("busy"), report.undo()).await)?;
        assert!(
            matches!(error.failure(), Failure::OtherPortInUse { port } if port == modem_port),
            "{error}"
        );
        drop(modem);
        let _undone = radio
            .change_settings(file("between"), report.undo())
            .await?;
        assert!(memory(&radio) == original, "{commands}: every byte is back");
        assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
    }
    Ok(())
}

/// Programs know the modem by the name of Menu 673.
#[tokio::test(start_paused = true)]
async fn a_radio_with_another_name_is_a_tm_d750_meanwhile() -> TestResult {
    let folder = Folder::new()?;
    let renamed = Setting::DvGatewayDeviceName.to("SHACK")?;
    let left_on = Setting::DvGatewayMode.to("Terminal Mode")?;
    for (number, before, changes) in [
        (0, &[renamed.clone()][..], 2),
        // Terminal Mode was turned on at the radio.
        (1, &[renamed.clone(), left_on], 1),
    ] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let settings = stored(factory()?.configuration(), before)?;
        let mut computer = Computer::with(&Settings::new(settings)?);
        computer.ports.push(port(PANEL, true));
        let mut radio = found(computer)?;
        let original = memory(&radio);
        let (mut modem, report) = radio.start_terminal(file("before")).await?;
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "{report}");
        assert_eq!(report.changed().len(), changes, "{report}");
        drop(modem);
        let _undone = radio
            .change_settings(file("between"), report.undo())
            .await?;
        assert!(memory(&radio) == original, "it has its own name again");
    }
    Ok(())
}

/// The port of the panel goes away once more after a restart, and ends the
/// connections to it.
#[tokio::test(start_paused = true)]
async fn the_modem_at_the_panel_is_opened_when_the_port_stays() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let steps_seen = watch(&mut radio);
    let (mut modem, _report) = radio.start_terminal(folder.file("before.d750")).await?;
    assert_eq!(taken(&steps_seen).last(), Some(&SessionStep::Settling));
    let now = radio.host().now();
    assert!(
        now >= MAIN_UNIT_IS_BACK + SETTLE_QUIET,
        "it waited: {now:?}"
    );
    radio.host().machine().pass(SETTLE_QUIET);
    assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn terminal_mode_needs_the_other_port_of_this_radio() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let only_one = Computer::with(&factory()?);
    let mut of_which = both()?;
    of_which.ports.push(port("COM5", true));
    for computer in [only_one, of_which] {
        let mut radio = found(computer)?;
        let error = failed(radio.start_terminal(&backup).await)?;
        assert_eq!(
            error.to_string(),
            format!(
                "{NO_OTHER_PORT}; nothing was changed; connect another USB port of the radio, and \
                 try again"
            )
        );
        assert!(matches!(error.failure(), Failure::OtherPortMissing));
        assert!(!was_programmed(&radio), "it is refused before that");
        assert!(!backup.exists(), "nothing to save");
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "all closed");
    }
    Ok(())
}

/// Two radios with one cable each look like one radio with two. Whose the other
/// port is shows when this radio has started again, and nothing is sent there.
#[tokio::test(start_paused = true)]
async fn no_other_radio_becomes_the_modem() -> TestResult {
    let folder = Folder::new()?;
    for (number, (name, own)) in [
        (MAIN_UNIT, Interface::MainUnitUsb),
        (PANEL, Interface::PanelUsb),
    ]
    .into_iter()
    .enumerate()
    {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let (computer, other) = two_radios_with_one_cable_each(own)?;
        let mut radio = TmD750::at_with(computer, name)?;
        let original = memory(&radio);
        // The first time it takes a start of the radio to find out.
        for written in [Written::Everything, Written::Nothing] {
            let start = radio.start_terminal(file(&format!("start {written:?}")));
            let error = failed(start.await)?;
            assert!(
                matches!(error.failure(), Failure::OtherPortMissing),
                "{name}: {error}"
            );
            assert_eq!(error.written(), written, "{name}: {error}");
            let undo = error.undo();
            assert_eq!(undo.is_empty(), written == Written::Nothing, "{name}");
            let undone = radio.change_settings(file(&format!("undo {written:?}")), undo);
            let _report = undone.await?;
            assert!(memory(&radio) == original, "{name}: every byte is back");
        }
        assert_eq!(commands(&other), Vec::<String>::new(), "{name}");

        let (computer, other) = two_radios_with_one_cable_each(own)?;
        let mut radio = TmD750::at_with(computer, name)?;
        let run = radio.run_terminal(file("run"), async |_terminal| {
            Err("the program has run".into())
        });
        let error = error_of(run.await)?;
        assert!(matches!(error, RunError::NotStarted(_)), "{name}: {error}");
        assert!(memory(&radio) == original, "{name}: every byte is back");
        assert_eq!(commands(&other), Vec::<String>::new(), "{name}");
    }
    Ok(())
}

/// D-STAR data mode can be on at the port that becomes the modem. The radio
/// would transmit every byte that comes there before.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_as_data() -> TestResult {
    let folder = Folder::new()?;
    let left_on = [
        Setting::DvInterface.to("USB (Panel)")?,
        Setting::DvDataMode.to("On")?.allow_transmit(),
    ];
    let settings = stored(factory()?.configuration(), &left_on)?;
    let mut computer = Computer::with(&Settings::new(settings)?);
    computer.ports.push(port(PANEL, true));
    let mut radio = TmD750::at_with(computer, MAIN_UNIT)?;
    set_to_dv(&radio);
    let original = memory(&radio);
    let mut seen = Vec::new();
    let run = radio.run_terminal(folder.file("before.d750"), async |mut terminal| {
        seen = changed(&terminal.report);
        let version = version(&mut terminal.modem).await?;
        assert_eq!(version, "TM-D750 RTM1.00");
        Ok(())
    });
    run.await?;
    let off = (Setting::DvDataMode, "Off".to_owned());
    assert!(seen.contains(&off), "{seen:?}");
    assert_eq!(radio.host().machine().data_sent, b"");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// A program that was stopped has left the mode on.
#[tokio::test(start_paused = true)]
async fn a_mode_that_is_on_is_used_as_it_is() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    radio.host().machine().set_gateway(2);
    let original = memory(&radio);
    let backup = folder.file("before.d750");
    let (mut modem, report) = radio.start_terminal(&backup).await?;
    assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00");
    assert_eq!(report.changed(), []);
    assert_eq!(report.undo(), []);
    assert_eq!(report.backup_file(), None);
    assert!(memory(&radio) == original, "nothing was written");
    drop(modem);
    let off = Setting::DvGatewayMode.to("Off")?;
    let _report = radio.change_settings(&backup, [off]).await?;
    assert_eq!(radio.host().machine().gateway, 0);

    // Without the other port there is no modem.
    let mut alone = fresh()?;
    alone.host().machine().set_gateway(2);
    let error = failed(alone.start_terminal(folder.file("alone.d750")).await)?;
    assert!(
        matches!(error.failure(), Failure::OtherPortMissing),
        "{error}"
    );
    Ok(())
}

/// The mode uses band A. A radio that starts with band B alone on the display
/// is no modem, and with PTT on band B it would transmit over the air.
#[tokio::test(start_paused = true)]
async fn the_bands_are_band_a_meanwhile() -> TestResult {
    let folder = Folder::new()?;
    let on_a = |setting| (setting, "A Band".to_owned());
    let control = || on_a(Setting::ControlBand);
    let ptt = || on_a(Setting::PttBand);
    let mode = || (Setting::DvGatewayMode, "Terminal Mode".to_owned());
    for (number, before, is_alone, control_band, changes) in [
        (0, "Off", true, "B Band", vec![mode(), control(), ptt()]),
        (1, "Off", false, "B Band", vec![mode(), control(), ptt()]),
        (2, "Off", false, "A Band", vec![mode(), ptt()]),
        // The radio holds these modes, but is no modem yet.
        (3, "Terminal Mode", true, "B Band", vec![control(), ptt()]),
        (
            4,
            "Direct Mode",
            true,
            "B Band",
            vec![mode(), control(), ptt()],
        ),
    ] {
        let before = [
            Setting::DvGatewayMode.to(before)?,
            Setting::ControlBand.to(control_band)?,
            Setting::PttBand.to("B Band")?,
        ];
        let mut settings = Settings::new(stored(factory()?.configuration(), &before)?)?;
        if is_alone {
            settings = with_one_band(&settings)?;
        }
        let mut computer = Computer::with(&settings);
        computer.ports.push(port(PANEL, true));
        let mut radio = found(computer)?;
        let original = memory(&radio);

        let backup = folder.file(&format!("{number}.d750"));
        let run = radio.run_terminal(backup, async |mut terminal| {
            assert_eq!(changed(&terminal.report), changes, "{number}");
            let version = version(&mut terminal.modem).await?;
            assert_eq!(version, "TM-D750 RTM1.00", "{number}");
            Ok(())
        });
        run.await?;
        assert!(memory(&radio) == original, "{number}: every byte is back");
    }
    Ok(())
}

/// The display hid the PTT band before, or somebody has switched it to one band
/// meanwhile. The mode is off afterwards all the same, and the old control band
/// is the PTT band as well.
#[tokio::test(start_paused = true)]
async fn a_hidden_ptt_band_does_not_keep_the_mode_on() -> TestResult {
    let folder = Folder::new()?;
    for (number, control, ptt, was_alone) in [
        (0, "B Band", "A Band", true),
        (1, "A Band", "B Band", true),
        (2, "B Band", "A Band", false),
        (3, "A Band", "B Band", false),
    ] {
        let before = [Setting::ControlBand.to(control)?, Setting::PttBand.to(ptt)?];
        let mut settings = Settings::new(stored(factory()?.configuration(), &before)?)?;
        if was_alone {
            settings = with_one_band(&settings)?;
        }
        let mut computer = Computer::with(&settings);
        computer.ports.push(port(PANEL, true));
        let mut radio = found(computer)?;
        let backup = folder.file(&format!("{number}.d750"));
        let run = radio.run_terminal(backup, async |terminal| {
            terminal.radio.host().machine().show_one_band();
            Ok(())
        });
        run.await?;
        let now = radio.read_settings().await?;
        for (setting, value) in [
            (Setting::DvGatewayMode, "Off"),
            (Setting::ControlBand, control),
            (Setting::PttBand, control),
        ] {
            assert_eq!(now.get(setting), value, "{number}: {setting}");
        }
    }
    Ok(())
}

/// Terminal Mode was on for a telephone. The modem goes back to its port,
/// whether it has answered here or not.
#[tokio::test(start_paused = true)]
async fn a_modem_at_another_port_goes_back_there() -> TestResult {
    let folder = Folder::new()?;
    let before = [
        Setting::DvGatewayMode.to("Terminal Mode")?,
        Setting::DvGatewayInterface.to("Bluetooth")?,
    ];
    let settings = Settings::new(stored(factory()?.configuration(), &before)?)?;
    for (number, fault) in [(0, None), (1, Some(Fault::SilentModem))] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let mut computer = Computer::with(&settings);
        computer.ports.push(port(PANEL, true));
        let mut radio = found(computer)?;
        radio.host().machine().fault = fault;
        let original = memory(&radio);

        let run = radio.run_terminal(file("run"), async |_terminal| Ok(()));
        let ended = run.await;
        assert_eq!(ended.is_err(), fault.is_some(), "{ended:?}");
        assert!(memory(&radio) == original, "after a run: {ended:?}");

        let undo = match radio.start_terminal(file("before")).await {
            Ok((_modem, report)) => report.undo(),
            Err(error) => error.undo(),
        };
        let old: Vec<String> = undo.iter().map(Change::to_string).collect();
        assert_eq!(old, ["Menu 986 DV Gateway Interface in PM Off: Bluetooth"]);
        let _undone = radio.change_settings(file("between"), undo).await?;
        assert!(memory(&radio) == original, "after a start");
    }
    Ok(())
}

/// The radio turns off a TNC on band A in this mode, and would leave it off.
#[tokio::test(start_paused = true)]
async fn the_tnc_of_band_a_is_put_back() -> TestResult {
    let folder = Folder::new()?;
    let before = [Setting::TncMode.to("APRS")?];
    let settings = Settings::new(stored(factory()?.configuration(), &before)?)?;
    let mode = || (Setting::DvGatewayMode, "Terminal Mode".to_owned());
    let tnc = || (Setting::TncMode, "Off".to_owned());
    for (band, changes) in [(0, vec![mode(), tnc()]), (1, vec![mode()])] {
        let file = |name: &str| folder.file(&format!("{band}{name}.d750"));
        let mut computer = Computer::with(&settings);
        computer.ports.push(port(PANEL, true));
        let mut radio = found(computer)?;
        radio.host().machine().tnc = (1, band);
        let original = memory(&radio);

        let run = radio.run_terminal(file("run"), async |terminal| {
            assert_eq!(changed(&terminal.report), changes, "{}", terminal.report);
            Ok(())
        });
        run.await?;
        assert!(memory(&radio) == original, "after a run");

        let (modem, report) = radio.start_terminal(file("before")).await?;
        drop(modem);
        let _undone = radio
            .change_settings(file("between"), report.undo())
            .await?;
        assert!(memory(&radio) == original, "after a start");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_modem_that_does_not_answer_leaves_the_way_back() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    set_fault(&radio, Fault::SilentModem);
    let error = failed(radio.start_terminal(&backup).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "the radio has not answered as a modem at {PANEL}; the changes were made; the backup \
             is {}; undo the changes, or set DV Gateway Mode (Menu 650) to Off at the radio",
            backup.display()
        )
    );
    assert_eq!(error.written(), Written::Everything);
    assert!(
        radio.host().now() >= MAIN_UNIT_IS_BACK + READINESS_BUDGET,
        "it tried for a minute"
    );
    let _undone = radio
        .change_settings(folder.file("between.d750"), error.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_while_the_modem_is_awaited_leaves_the_way_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    set_fault(&radio, Fault::SilentModem);
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Settling {
            stop.stop();
        }
    });
    let error = failed(radio.start_terminal(folder.file("before.d750")).await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    assert_eq!(error.written(), Written::Everything);
    assert!(radio.host().now() < READINESS_BUDGET, "at once");
    let _undone = radio
        .change_settings(folder.file("between.d750"), error.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}
