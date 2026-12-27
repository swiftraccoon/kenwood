//! The calls that do a whole task.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::repeater_list::RepeaterListKind;
use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, Written};
use kenwood_tmd750::transport::discover_serial;
use kenwood_tmd750::types::{
    CatMemoryChannelRecord, Frequency, MemoryChannelAddress, OperatingMode, StoredCallsign,
    TncMode, TuningMode,
};
use kenwood_tmd750::{
    Band, DvGatewayMode, MemoryPart, Profile, ResetKind, Setting, StartupPicture, StatusEvent,
    TmD750, UsbRole,
};

use crate::checks::one_call;
use crate::checks::records::plain;
use crate::checks::{Findings, TestResult};
use crate::support::{check_tasks, interface, on_a_radio_like_new, prepare, role};

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_task_is_done_in_one_call() -> TestResult {
    let picture = [MemoryPart::StartupPicture(Profile::Pm5)];
    on_a_radio_like_new("tasks", &picture, async |like_new, findings| {
        check_tasks!(
            like_new,
            findings,
            [
                dr_mode_begins_with_a_repeater,
                a_change_is_an_event,
                the_position_is_read,
                kiss_mode_begins_and_ends,
                the_radio_becomes_a_modem,
                a_startup_picture_is_changed,
                a_vfo_reset_keeps_the_rest,
                one_call::settings_are_changed_in_direct_mode,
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
        check_tasks!(like_new, findings, [one_call::every_part_is_put_back]);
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

/// The repeater is found by its callsign. The restore ends DR mode.
async fn dr_mode_begins_with_a_repeater(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("vfo.d750");
    let _report = tm_d750
        .change_memory(&before, |memory| {
            let profile = Settings::new(memory.clone())?.active_profile();
            let callsign = StoredCallsign::new("W2AW   C")?;
            let selection = DrSelection::find(memory, RepeaterListKind::Repeater, callsign)?;
            selection.activate(memory, profile, Band::A)?;
            Ok(())
        })
        .await?;
    let status = tm_d750.read_status().await?;
    let band = status.band(Band::A);
    let found = (band.tuning(), band.mode(), band.frequency().as_hz());
    let expected = (TuningMode::DStarRepeater, OperatingMode::Dr, 145_300_000);
    findings.holds(found == expected, format!("DR mode: {found:?}"));

    let report = tm_d750.restore(folder.join("dr.d750"), before).await?;
    findings.holds(report.kept().is_empty(), &report);
    let status = tm_d750.read_status().await?;
    let tuning = status.band(Band::A).tuning();
    let is_dr = tuning == TuningMode::DStarRepeater;
    findings.holds(!is_dr, "DR mode is still on");
    Ok(())
}

async fn a_change_is_an_event(
    tm_d750: &mut TmD750,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    radio.close().await?;
    let mut live = tm_d750.watch().await?;
    let (band, to) = (Band::A, Frequency::new(146_940_000)?);
    let from = live.status().band(band).frequency();
    live.radio().await.set_frequency(band, to).await?;
    let expected = StatusEvent::Frequency { band, from, to };
    let reported = async {
        while let Some(event) = live.next().await {
            if event? == expected {
                return Ok::<_, kenwood_tmd750::Error>(true);
            }
        }
        Ok(false)
    };
    let reported = tokio::time::timeout(Duration::from_secs(10), reported).await;
    let is_reported = matches!(reported, Ok(Ok(true)));
    findings.holds(is_reported, format!("{expected}: {reported:?}"));
    live.stop().await.close().await?;
    Ok(())
}

/// The receiver sends its data to this port for the time of the call. It can have no
/// fix yet.
async fn the_position_is_read(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let changes = [
        Setting::BuiltInGps.to("On")?,
        Setting::GpsOutputInterface.to(interface(tm_d750)?)?,
    ];
    let file = folder.join("position.d750");
    let _report = tm_d750.change_settings(file, changes).await?;
    let _fix = findings.value("the position", tm_d750.read_position().await);
    let status = tm_d750.read_status().await?;
    findings.holds(!status.gps().pc_output, "the GPS data goes on");
    Ok(())
}

/// The next call ends the KISS mode that a stopped program has left on.
async fn kiss_mode_begins_and_ends(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let port = Setting::KissInterface.to(interface(tm_d750)?)?;
    let _report = tm_d750
        .change_settings(folder.join("kiss.d750"), [port])
        .await?;
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    radio.close().await?;

    let mut kiss = tm_d750.enter_kiss(Band::A).await?;
    let heard = tokio::time::timeout(Duration::from_secs(3), kiss.receive()).await;
    findings.holds(!matches!(heard, Ok(Err(_))), format!("{heard:?}"));
    kiss.exit().await?.close().await?;
    let tnc = tm_d750.read_status().await?.tnc();
    findings.holds(tnc.mode == TncMode::Off, format!("ended: {tnc}"));

    let left_on = tm_d750.enter_kiss(Band::A).await?;
    drop(left_on);
    let tnc = tm_d750.read_status().await?.tnc();
    findings.holds(tnc.mode == TncMode::Off, format!("left on: {tnc}"));
    Ok(())
}

/// Terminal Mode needs both USB ports. The commands use the one of the operation
/// panel, and without the other one nothing is changed.
async fn the_radio_becomes_a_modem(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    if role(tm_d750)? != UsbRole::OperationPanel {
        println!("  Terminal Mode was not tried: TMD750_PORT is not the port of the panel");
        return Ok(());
    }
    let ports = discover_serial()?;
    let has_other = ports
        .iter()
        .any(|port| port.usb_role() == Some(UsbRole::MainUnit));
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

/// Every point of the picture is read as it was written, and the file has the old one.
async fn a_startup_picture_is_changed(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut points = Vec::new();
    for row in 0..StartupPicture::HEIGHT {
        for column in 0..StartupPicture::WIDTH {
            let [low, high, ..] = column.to_le_bytes();
            let [line, ..] = row.to_le_bytes();
            points.extend([low, line, low ^ line ^ high]);
        }
    }
    let picture = StartupPicture::from_rgb(&points)?;
    let (profile, file) = (Profile::Pm5, folder.join("old.bmp"));
    let report = tm_d750
        .change_startup_picture_in(profile, &file, &picture)
        .await?;
    findings.holds(report.picture_changed(), &report);
    let found = tm_d750.read_startup_picture_in(profile).await?;
    findings.holds(found == picture, "another picture is stored");

    let old = StartupPicture::from_bmp(&std::fs::read(file)?)?;
    let _report = tm_d750
        .change_startup_picture_in(profile, folder.join("new.bmp"), &old)
        .await?;
    let _report = tm_d750
        .change_settings(folder.join("picture.d750"), report.undo())
        .await?;
    let found = tm_d750.read_startup_picture_in(profile).await?;
    findings.holds(found == old, "the old picture is not back");
    Ok(())
}

async fn a_vfo_reset_keeps_the_rest(
    tm_d750: &mut TmD750,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    let address = MemoryChannelAddress::regular(7)?;
    let record = CatMemoryChannelRecord::from_channel(plain(146_940_000)?, true);
    let _stored = radio.write_memory_channel(address, record.clone()).await?;
    let before = radio.get_frequency(Band::A).await?;
    radio.close().await?;

    let file = folder.join("used.d750");
    let _held = tm_d750.reset(file, ResetKind::Vfo).await?;
    let inhibit = tm_d750.read_setting(Setting::TxInhibit).await?;
    findings.holds(inhibit.is_on(), "the settings were reset");
    let mut radio = tm_d750.connect().await?;
    let after = radio.get_frequency(Band::A).await?;
    findings.holds(after != before, format!("the VFO is still on {after}"));
    let channel = radio.get_memory_channel(address).await;
    findings.equal("the channel", channel, &Some(record));
    radio.close().await?;
    Ok(())
}
