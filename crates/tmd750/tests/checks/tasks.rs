//! What a user does with the radio, by one call each. Every check puts its
//! files into a folder of its own.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::repeater_list::RepeaterListKind;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, CatMemoryChannelRecord, Frequency, MemoryChannelAddress,
    OperatingMode, SelectableTncMode, StoredCallsign, TncMode, TuningMode,
};
use kenwood_tmd750::{
    Band, Profile, Radio, ResetKind, Setting, StartupPicture, StatusEvent, TmD750,
};
use kenwood_transport::Transport;

use super::commands::BANDS;
use super::records::plain;
use super::tuning::fm;
use super::{Failure, Findings, TestResult};

/// The interface of the radio that this computer is connected to.
pub(crate) fn interface<H: ControlHost>(tm_d750: &TmD750<H>) -> Result<Interface, Failure> {
    let interface = tm_d750.endpoint().interface();
    Ok(interface.ok_or("this port takes no commands")?)
}

/// Show both bands, on 146.52 MHz in VFO mode, and receive no packets.
pub(crate) async fn prepare<T: Transport>(radio: &mut Radio<T>) -> TestResult {
    radio.set_band_display(BandDisplay::Dual).await?;
    let on_band_a = BandControl {
        control: Band::A,
        ptt: Band::A,
    };
    radio.set_band_control(on_band_a).await?;
    for band in BANDS {
        let _record = radio.tune(band, &fm(146_520_000)?).await?;
    }
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    Ok(())
}

/// The repeater is found by its callsign in the list, which holds the
/// [`REPEATERS`](super::steps::REPEATERS). The restore ends DR mode.
pub(crate) async fn dr_mode_begins_with_a_repeater<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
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

pub(crate) async fn a_change_is_an_event<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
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

/// The receiver sends its data to this interface for the time of the call. It
/// can have no fix yet.
pub(crate) async fn the_position_is_read<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let changes = [
        Setting::BuiltInGps.to("On")?,
        Setting::GpsOutputInterface.to(interface(tm_d750)?.menu_value())?,
    ];
    let file = folder.join("position.d750");
    let _report = tm_d750.change_settings(file, changes).await?;
    let _fix = findings.value("the position", tm_d750.read_position().await);
    let status = tm_d750.read_status().await?;
    findings.holds(!status.gps().pc_output, "the GPS data goes on");
    Ok(())
}

/// The next call ends the KISS mode that a stopped program has left on.
pub(crate) async fn kiss_mode_begins_and_ends<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let port = Setting::KissInterface.to(interface(tm_d750)?.menu_value())?;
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

/// Every point of the picture is read as it was written, and the file has the
/// old one.
pub(crate) async fn a_startup_picture_is_changed<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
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

/// It keeps the settings, among them whether Bluetooth is on, and the channels.
pub(crate) async fn a_vfo_reset_keeps_the_rest<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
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

    let settings = tm_d750.read_settings().await?;
    let file = folder.join("used.d750");
    let _held = tm_d750.reset(file, ResetKind::Vfo).await?;
    let differences = settings.differences(&tm_d750.read_settings().await?);
    let what = format!("settings were reset: {differences:?}");
    findings.holds(differences.is_empty(), what);
    let mut radio = tm_d750.connect().await?;
    let after = radio.get_frequency(Band::A).await?;
    findings.holds(after != before, format!("the VFO is still on {after}"));
    let channel = radio.get_memory_channel(address).await;
    findings.equal("the channel", channel, &Some(record));
    radio.close().await?;
    Ok(())
}
