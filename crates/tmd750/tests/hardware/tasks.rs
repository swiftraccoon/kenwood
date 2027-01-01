//! The calls that do a whole task.

use std::path::Path;

use kenwood_tmd750::tm_d750::{Failure as CallFailure, RunError, Written};
use kenwood_tmd750::transport::{Interface, SerialCandidate};
use kenwood_tmd750::types::{DvGatewayMode, SquelchLevel};
use kenwood_tmd750::{Band, MemoryPart, Profile, TmD750};
use kenwood_transport::Transport;

use crate::checks::tasks::interface;
use crate::checks::{Failure, Findings, TestResult, dstar, one_call, programs, tasks};
use crate::support::{check_tasks, connected, other_usb_port};

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_task_is_done_in_one_call() -> TestResult {
    let parts = [
        MemoryPart::StartupPicture(Profile::Pm5),
        MemoryPart::ReceivedLists,
    ];
    check_tasks!(
        "tasks",
        &parts,
        [
            tasks::dr_mode_begins_with_a_repeater,
            tasks::dr_mode_begins_with_a_hotspot,
            tasks::a_repeater_is_stored_in_an_empty_channel,
            tasks::d_star_channels_are_recalled_with_their_repeaters,
            tasks::a_change_is_an_event,
            tasks::the_position_is_read,
            the_position_is_read_at_the_other_port,
            tasks::kiss_mode_begins_and_ends,
            two_programs_use_the_radio,
            a_line_of_another_program_changes_no_answer,
            the_last_command_before_closing_arrives,
            the_radio_becomes_a_modem,
            the_port_of_a_modem_is_named,
            calls_are_listed_with_their_positions,
            tasks::a_startup_picture_is_changed,
            tasks::a_locked_radio_takes_commands,
            tasks::a_vfo_reset_keeps_the_rest,
            each_slot_has_its_own_answer,
            one_call::a_file_for_the_card_is_complete,
            one_call::a_profile_is_reset,
            one_call::a_profile_is_copied,
            one_call::a_radio_that_starts_is_waited_for,
            one_call::the_panel_takes_no_clock_setting_back,
            one_call::settings_are_changed_in_direct_mode,
            one_call::a_slow_display_does_not_end_a_call,
            one_call::wlan_is_turned_off_and_on,
            one_call::a_long_call_turns_wlan_off,
            // If the mode stays on after a failure, what the next check sends to that
            // port would be data.
            data_mode_is_on_for_a_program,
        ]
    )
}

/// The radio would lose all of these parts if the damaged file made it reset
/// its settings.
#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_part_is_put_back() -> TestResult {
    if connected()?.endpoint().uses_bluetooth() {
        println!("nothing was tried: this needs a USB port, because it unpairs this computer");
        return Ok(());
    }
    let parts = [
        MemoryPart::AccessPoints,
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::ReceivedLists,
        MemoryPart::StartupPicture(Profile::Pm2),
    ];
    check_tasks!(
        "parts",
        &parts,
        [
            one_call::every_part_is_put_back,
            one_call::a_damaged_file_is_restored,
        ]
    )
}

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn an_interrupted_call_leaves_the_radio_in_order() -> TestResult {
    check_tasks!(
        "interrupted",
        &[],
        [
            one_call::a_signal_stops_a_call,
            one_call::a_call_is_dropped_anywhere,
        ]
    )
}

/// The radio at another USB port than the one in use, for what `task` says.
fn other_program(tm_d750: &TmD750, task: &str) -> Result<Option<TmD750>, Failure> {
    let Some(port) = other_usb_port(tm_d750)? else {
        println!("  {task} was not tried: there is no other USB port of the radio");
        return Ok(None);
    };
    Ok(Some(TmD750::at(&port.path)?))
}

/// Each program has each of the USB ports once. Over Bluetooth, the other one
/// has a USB port.
async fn two_programs_use_the_radio(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let Some(mut other) = other_program(tm_d750, "A second program")? else {
        return Ok(());
    };
    let (here, there) = (folder.join("here"), folder.join("there"));
    for folder in [&here, &there] {
        std::fs::create_dir(folder)?;
    }
    programs::two_programs_use_the_radio(tm_d750, &mut other, &here, findings).await?;
    if tm_d750.endpoint().uses_bluetooth() {
        // A call over USB does not notice a program over Bluetooth.
        return Ok(());
    }
    programs::two_programs_use_the_radio(&mut other, tm_d750, &there, findings).await
}

/// Each program sends the lines once.
async fn a_line_of_another_program_changes_no_answer(
    tm_d750: &mut TmD750,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let Some(mut other) = other_program(tm_d750, "A line of a second program")? else {
        return Ok(());
    };
    programs::a_line_of_another_program_changes_no_answer(tm_d750, &mut other, findings).await?;
    programs::a_line_of_another_program_changes_no_answer(&mut other, tm_d750, findings).await
}

/// The radio carries out what a program sends to a USB port right before it
/// closes the connection.
async fn the_last_command_before_closing_arrives(
    tm_d750: &mut TmD750,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if !tm_d750.endpoint().uses_bluetooth() {
        the_last_command_arrives(tm_d750, findings).await?;
    }
    match other_program(tm_d750, "The last command at another port")? {
        Some(mut other) => the_last_command_arrives(&mut other, findings).await,
        None => Ok(()),
    }
}

/// Set the squelch level of band A without waiting for the answer, several
/// times.
async fn the_last_command_arrives(tm_d750: &mut TmD750, findings: &mut Findings) -> TestResult {
    let port = tm_d750.endpoint().clone();
    for level in [3, 9, 1, 12, 7] {
        let mut connection = tm_d750.connect().await?.into_transport();
        connection
            .write(format!("SQ 0,{level}\r").as_bytes())
            .await?;
        connection.close().await?;
        let mut radio = tm_d750.connect().await?;
        let found = radio.get_squelch(Band::A).await;
        let expected = SquelchLevel::new(level)?;
        let what = format!("{port}: the squelch level sent right before closing");
        findings.equal(what, found, &expected);
        radio.close().await?;
    }
    Ok(())
}

async fn the_position_is_read_at_the_other_port(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let Some(other) = other_program(tm_d750, "The position at another port")? else {
        return Ok(());
    };
    let there = interface(&other)?;
    let _fix = tasks::position_from(there, tm_d750, folder, findings).await?;
    Ok(())
}

/// Which slots have a card is not known here.
async fn each_slot_has_its_own_answer(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let [main_unit, panel] = tasks::usable_cards(tm_d750, folder, findings).await?;
    println!("  A card in the main unit: {main_unit}, in the operation panel: {panel}");
    Ok(())
}

/// The port of the main unit, which can become the modem of Terminal Mode when
/// the commands use the port of the operation panel.
fn modem_port(tm_d750: &TmD750) -> Result<Option<SerialCandidate>, Failure> {
    if interface(tm_d750)? != Interface::PanelUsb {
        println!("  Terminal Mode was not tried: TMD750_PORT is not the port of the panel");
        return Ok(None);
    }
    let port = other_usb_port(tm_d750)?;
    if port.is_none() {
        println!("  Terminal Mode was not tried: only one USB port is connected");
    }
    Ok(port)
}

/// Without a port for the modem, nothing is changed.
async fn the_radio_becomes_a_modem(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if modem_port(tm_d750)?.is_some() {
        return one_call::the_radio_becomes_a_modem(tm_d750, folder, findings).await;
    }
    if interface(tm_d750)? != Interface::PanelUsb {
        return Ok(());
    }
    let run = tm_d750.run_terminal(folder.join("radio.d750"), async |_terminal| Ok(()));
    let error = run.await.err().ok_or("no port is left for the modem")?;
    let is_named = matches!(
        &error,
        RunError::NotStarted(error)
            if matches!(error.failure(), CallFailure::OtherPortMissing)
                && error.written() == Written::Nothing
    );
    findings.holds(is_named, &error);
    let gateway = tm_d750.read_status().await?.gateway();
    findings.holds(gateway == DvGatewayMode::Off, format!("{gateway:?}"));
    Ok(())
}

async fn the_port_of_a_modem_is_named(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let Some(port) = modem_port(tm_d750)? else {
        return Ok(());
    };
    let mut other = TmD750::at(&port.path)?;
    programs::the_port_of_a_modem_is_named(tm_d750, &mut other, folder, findings).await
}

async fn data_mode_is_on_for_a_program(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if other_usb_port(tm_d750)?.is_none() {
        println!("  D-STAR data mode was not tried: only one port is connected");
        return Ok(());
    }
    dstar::data_mode_is_on_for_a_program(tm_d750, folder, findings).await
}

async fn calls_are_listed_with_their_positions(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if modem_port(tm_d750)?.is_none() {
        return Ok(());
    }
    dstar::calls_are_listed_with_their_positions(tm_d750, folder, findings).await
}
