//! Terminal Mode in one call.

use kenwood_transport::Transport;
use mmdvm::probe::{ProbeError, probe_version};

use super::*;
use crate::radio::readiness::{READINESS_BUDGET, SETTLE_QUIET};
use crate::settings::ChangeReport;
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
    let of_another = both()?;
    of_another.machine().panel_serial = "B7654321";
    let mut of_which = both()?;
    of_which.ports.push(port("COM5", true));
    for computer in [only_one, of_another, of_which] {
        let mut radio = found(computer)?;
        let error = failed(radio.start_terminal(&backup).await)?;
        assert_eq!(
            error.to_string(),
            "no other USB port of the radio was found: Terminal Mode makes one a modem, which \
             takes no commands; nothing was changed; connect another USB port of the radio"
        );
        assert!(matches!(error.failure(), Failure::OtherPortMissing));
        assert!(!was_programmed(&radio), "it is refused before that");
        assert!(!backup.exists(), "nothing to save");
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "all closed");
    }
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
