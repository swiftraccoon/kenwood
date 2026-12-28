//! The calls that do a whole task.

use std::path::Path;

use kenwood_tmd750::tm_d750::{Failure as CallFailure, Written};
use kenwood_tmd750::transport::{Interface, discover_serial};
use kenwood_tmd750::types::DvGatewayMode;
use kenwood_tmd750::{MemoryPart, Profile, TmD750};

use crate::checks::tasks::interface;
use crate::checks::{Findings, TestResult, one_call, tasks};
use crate::support::{check_tasks, on_a_radio_like_new};

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_task_is_done_in_one_call() -> TestResult {
    let picture = [MemoryPart::StartupPicture(Profile::Pm5)];
    on_a_radio_like_new("tasks", &picture, async |like_new, findings| {
        check_tasks!(
            like_new,
            findings,
            [
                tasks::dr_mode_begins_with_a_repeater,
                tasks::a_repeater_is_stored_in_an_empty_channel,
                tasks::a_change_is_an_event,
                tasks::the_position_is_read,
                tasks::kiss_mode_begins_and_ends,
                the_radio_becomes_a_modem,
                tasks::a_startup_picture_is_changed,
                tasks::a_locked_radio_takes_commands,
                tasks::a_vfo_reset_keeps_the_rest,
                one_call::a_profile_is_reset,
                one_call::a_radio_that_starts_is_waited_for,
                one_call::settings_are_changed_in_direct_mode,
                one_call::a_slow_display_does_not_end_a_call,
            ]
        );
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_part_is_put_back() -> TestResult {
    let parts = [
        MemoryPart::AccessPoints,
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::ReceivedLists,
        MemoryPart::StartupPicture(Profile::Pm2),
    ];
    on_a_radio_like_new("parts", &parts, async |like_new, findings| {
        check_tasks!(like_new, findings, [parts_are_put_back]);
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn an_interrupted_call_leaves_the_radio_in_order() -> TestResult {
    on_a_radio_like_new("interrupted", &[], async |like_new, findings| {
        check_tasks!(
            like_new,
            findings,
            [
                one_call::a_signal_stops_a_call,
                one_call::a_call_is_dropped_anywhere,
            ]
        );
        Ok(())
    })
    .await
}

/// Terminal Mode needs both USB ports. The commands use the one of the
/// operation panel, and without the other one nothing is changed.
async fn the_radio_becomes_a_modem(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if interface(tm_d750)? != Interface::PanelUsb {
        println!("  Terminal Mode was not tried: TMD750_PORT is not the port of the panel");
        return Ok(());
    }
    let has_other = discover_serial()?
        .iter()
        .any(|port| port.interface() == Some(Interface::MainUnitUsb));
    let started = tm_d750.start_terminal(folder.join("radio.d750")).await;
    let gateway = tm_d750.read_status().await?.gateway();
    match started {
        Ok((modem, report)) => {
            findings.holds(gateway == DvGatewayMode::Terminal, format!("{gateway:?}"));
            drop(modem);
            let file = folder.join("modem.d750");
            let _undone = tm_d750.change_settings(file, report.undo()).await?;
            let gateway = tm_d750.read_status().await?.gateway();
            findings.holds(gateway == DvGatewayMode::Off, format!("{gateway:?}"));
        }
        Err(error) if !has_other => {
            println!("  Terminal Mode was not tried: only one USB port is connected");
            let is_named = matches!(error.failure(), CallFailure::OtherPortMissing);
            findings.holds(is_named, &error);
            findings.holds(error.written() == Written::Nothing, &error);
            findings.holds(gateway == DvGatewayMode::Off, format!("{gateway:?}"));
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// The parts include the list of the paired devices, which the radio may need
/// for this connection.
async fn parts_are_put_back(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if tm_d750.endpoint().uses_bluetooth() {
        println!("  The parts were not changed: this needs a USB port");
        return Ok(());
    }
    one_call::every_part_is_put_back(tm_d750, folder, findings).await
}
