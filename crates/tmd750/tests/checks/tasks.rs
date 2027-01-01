//! What a user does with the radio, by one call each. Every check puts its
//! files into a folder of its own.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::repeater_list::{
    RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterRecord,
};
use kenwood_tmd750::memory::vfo::VfoMemory;
use kenwood_tmd750::memory::{ChannelEdit, MemoryGroup};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, CatMemoryChannelRecord, ChannelRepeater, ChannelTone,
    ChannelTransmit, CurrentMemorySelector, DstarCallsign, Frequency, MemoryChannelAddress,
    OffsetFrequency, OperatingMode, ResetKind, SelectableMode, SelectableTncMode, ShiftDirection,
    StepCount, StepDirection, StoredCallsign, TncMode, ToneCode, Tuning, TuningMode, UrCallsign,
};
use kenwood_tmd750::{
    Band, Channels, Configuration, Error, LiveStatus, Profile, Radio, Setting, StartupPicture,
    StatusEvent, TmD750,
};
use kenwood_transport::Transport;
use nmea_codec::Fix;
use tokio::time::{Instant, sleep};

use super::commands::BANDS;
use super::lists::text;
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
/// [`REPEATERS`](super::steps::REPEATERS).
pub(crate) async fn dr_mode_begins_with_a_repeater<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("no repeater in use.d750");
    let _report = tm_d750
        .change_memory(&before, |memory| {
            let callsign = DstarCallsign::with_module("W2AW", 'C')?;
            use_on_band_a(memory, RepeaterListKind::Repeater, callsign)
        })
        .await?;
    let expected = (145_300_000, ShiftDirection::Minus);
    dr_mode_ends_with_a_restore(tm_d750, &before, expected, findings).await
}

/// A hotspot is put into its list, which the restore empties again.
pub(crate) async fn dr_mode_begins_with_a_hotspot<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("no hotspot.d750");
    let _report = tm_d750
        .change_memory(&before, |memory| {
            let callsign = DstarCallsign::with_module("W1AW", 'B')?;
            let frequency = RepeaterFrequency::from_mhz_str("433.6125")?;
            let mut hotspot = RepeaterRecord::hotspot(callsign, frequency);
            hotspot.set_name(text("At home")?);
            RepeaterList::from_records(RepeaterListKind::Hotspot, vec![hotspot])?.store(memory)?;
            use_on_band_a(memory, RepeaterListKind::Hotspot, callsign)
        })
        .await?;
    let expected = (433_612_500, ShiftDirection::Simplex);
    dr_mode_ends_with_a_restore(tm_d750, &before, expected, findings).await
}

/// Put band A in DR mode on this entry of a list.
fn use_on_band_a(
    memory: &mut Configuration,
    kind: RepeaterListKind,
    callsign: DstarCallsign,
) -> TestResult {
    let profile = memory.active_profile()?;
    DrSelection::find(memory, kind, callsign)?.activate(memory, profile, Band::A)?;
    Ok(())
}

/// Band A is in DR mode with this frequency and shift, until the file `before`
/// is restored.
async fn dr_mode_ends_with_a_restore<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    before: &Path,
    (hz, shift): (u32, ShiftDirection),
    findings: &mut Findings,
) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    let tuning = radio.get_tuning_mode(Band::A).await;
    findings.equal("the tuning mode", tuning, &TuningMode::DStarRepeater);
    let mode = radio.get_operating_mode(Band::A).await;
    findings.equal("the mode", mode, &OperatingMode::Dr);
    let record = radio.get_channel_record(Band::A).await;
    let record = record.map(|record| (record.receive_frequency.as_hz(), record.shift()));
    findings.equal("the frequency and the shift", record, &(hz, shift));
    radio.close().await?;

    let report = tm_d750
        .restore(before.with_extension("after.d750"), before)
        .await?;
    findings.holds(report.kept().is_empty(), &report);
    let status = tm_d750.read_status().await?;
    let tuning = status.band(Band::A).tuning();
    let is_dr = tuning == TuningMode::DStarRepeater;
    findings.holds(!is_dr, "DR mode is still on");
    Ok(())
}

/// The radio uses a D-STAR channel with the repeaters that the library stored,
/// on either band. The restore empties the channels.
pub(crate) async fn d_star_channels_are_recalled_with_their_repeaters<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("no D-STAR channels.d750");
    let report = tm_d750
        .change_memory(&before, |memory| {
            let mut channels = Channels::read(memory)?;
            let addresses = add_d_star_channels(&mut channels)?;
            channels.store(memory)?;
            Ok((memory.active_profile()?, channels, addresses))
        })
        .await?;
    let (profile, channels, addresses) = report.into_value();
    for pair in addresses.chunks(BANDS.len()) {
        let mut radio = tm_d750.connect().await?;
        for (band, address) in BANDS.into_iter().zip(pair.iter().copied()) {
            let entry = channels.entry(address)?;
            let stored = entry.record().ok_or("it is stored")?.cat_record()?;
            let what = format!("channel {address} on band {band}");
            let command = radio.get_memory_channel(address).await;
            let command = command.map(|record| record.map(|record| record.channel));
            findings.equal(&what, command, &Some(stored.clone()));
            radio.recall_channel(band, address).await?;
            findings.equal(&what, radio.get_channel_record(band).await, &stored);
        }
        radio.close().await?;

        let memory = tm_d750.read_memory(&VfoMemory::regions(profile)).await?;
        let vfo = VfoMemory::read(&memory, profile)?;
        for (band, address) in BANDS.into_iter().zip(pair.iter().copied()) {
            let entry = channels.entry(address)?;
            let in_use = vfo.in_use(band);
            findings.holds(
                entry.record() == Some(in_use),
                format!("channel {address} on band {band}: {in_use:?}"),
            );
            let state = (vfo.tuning_mode(band), vfo.memory_channel(band));
            let channel = Some(CurrentMemorySelector::Address(address));
            findings.holds(
                state == (TuningMode::Memory, channel),
                format!("channel {address} on band {band}: {state:?}"),
            );
        }
    }
    let file = folder.join("D-STAR channels.d750");
    let _report = tm_d750.restore(file, before).await?;
    Ok(())
}

/// Store a channel for every way to a destination, in DV and in DR mode.
fn add_d_star_channels(channels: &mut Channels) -> Result<Vec<MemoryChannelAddress>, Failure> {
    let repeater = StoredCallsign::new("W1AW   B")?;
    let other = StoredCallsign::new("W1AW   C")?;
    let gateway = StoredCallsign::new("W1AW   G")?;
    let ways = [
        ChannelRepeater::Direct,
        ChannelRepeater::Repeater(repeater),
        ChannelRepeater::IntraZone { repeater, other },
        ChannelRepeater::Gateway { repeater, gateway },
    ];
    let frequency = Frequency::from_mhz_str("442.100")?;
    let mut addresses = Vec::new();
    for mode in [OperatingMode::Dv, OperatingMode::Dr] {
        for way in ways {
            // A channel in DR mode has a repeater.
            if (mode, way) == (OperatingMode::Dr, ChannelRepeater::Direct) {
                continue;
            }
            let address = MemoryChannelAddress::regular(40 + u16::try_from(addresses.len())?)?;
            let edit = ChannelEdit {
                frequency: Some(frequency),
                transmit: Some(ChannelTransmit::Plus(OffsetFrequency::new(5_000_000)?)),
                mode: Some(mode),
                ur_call: Some(UrCallsign::new("REF030CL")?),
                repeater: Some(way),
                ..ChannelEdit::default()
            };
            channels.edit(address, &edit)?;
            addresses.push(address);
        }
    }
    Ok(addresses)
}

/// A [`Tuning`] and an edit with the same values fill an empty channel in the
/// same way, and a band uses it with its offset and its tone. The restore
/// empties both channels.
pub(crate) async fn a_repeater_is_stored_in_an_empty_channel<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let channels = [
        MemoryChannelAddress::regular(41)?,
        MemoryChannelAddress::regular(942)?,
    ];
    let [set, edited] = channels;
    let empty = tm_d750
        .change_memory(folder.join("channels.d750"), move |memory| {
            let mut stored = Channels::read(memory)?;
            for channel in channels {
                stored.clear(channel);
            }
            stored.store(memory)?;
            Ok(())
        })
        .await?;
    findings.holds(empty.changed().is_empty(), &empty);

    let frequency = Frequency::from_mhz_str("146.940")?;
    let transmit = ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?);
    let tone = ChannelTone::Tone(ToneCode::from_hz_str("100.0")?);
    let repeater = Tuning::new(frequency, SelectableMode::Fm)
        .transmit(transmit)
        .tone(tone);
    let edit = ChannelEdit {
        frequency: Some(frequency),
        transmit: Some(transmit),
        tone: Some(tone),
        group: Some(MemoryGroup::new(3)?),
        ..ChannelEdit::default()
    };
    let before = folder.join("empty.d750");
    let _report = tm_d750
        .change_memory(&before, move |memory| {
            let mut stored = Channels::read(memory)?;
            stored.set(set, repeater)?;
            stored.set_group(set, MemoryGroup::new(3)?)?;
            stored.edit(edited, &edit)?;
            stored.store(memory)?;
            Ok(())
        })
        .await?;
    let expected = CatMemoryChannelRecord::from(repeater);
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    for channel in channels {
        let found = radio.get_memory_channel(channel).await;
        findings.equal(format!("channel {channel}"), found, &Some(expected.clone()));
        radio.recall_channel(Band::A, channel).await?;
        let tuned = radio.get_channel_record(Band::A).await;
        findings.equal(format!("band A on {channel}"), tuned, &expected.channel);
    }
    radio.close().await?;

    let _report = tm_d750.restore(folder.join("filled.d750"), before).await?;
    let mut radio = tm_d750.connect().await?;
    for channel in channels {
        let found = radio.get_memory_channel(channel).await;
        findings.equal(format!("channel {channel} afterwards"), found, &None);
    }
    radio.close().await?;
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
    is_reported(&mut live, &expected, findings).await;
    live.stop().await.close().await?;
    Ok(())
}

/// Check that `live` reports this event soon.
pub(super) async fn is_reported<T: Transport + 'static>(
    live: &mut LiveStatus<T>,
    expected: &StatusEvent,
    findings: &mut Findings,
) {
    let reported = async {
        while let Some(event) = live.next().await {
            if event? == *expected {
                return Ok::<_, Error>(true);
            }
        }
        Ok(false)
    };
    let reported = tokio::time::timeout(Duration::from_secs(10), reported).await;
    let is_reported = matches!(reported, Ok(Ok(true)));
    findings.holds(is_reported, format!("{expected}: {reported:?}"));
}

/// The receiver sends its data to the interface in use for the time of the
/// call. It can have no fix yet.
pub(crate) async fn the_position_is_read<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let here = interface(tm_d750)?;
    let _fix = position_from(here, tm_d750, folder, findings).await?;
    Ok(())
}

/// The position, while Menu 982 names `output` for the data of the receiver.
/// That can be another port of the radio than the one in use.
pub(crate) async fn position_from<H: ControlHost>(
    output: Interface,
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> Result<Option<Fix>, Failure> {
    let in_use = interface(tm_d750)?;
    let changes = [
        Setting::BuiltInGps.to("On")?,
        Setting::GpsOutputInterface.to(output.menu_value())?,
    ];
    let file = folder.join(format!("position at {output}.d750"));
    let _report = tm_d750.change_settings(file, changes).await?;
    let fix = findings.value("the position", tm_d750.read_position().await);
    let status = tm_d750.read_status().await?;
    findings.holds(!status.gps().pc_output, "the GPS data goes on");
    let now = interface(tm_d750)?;
    findings.holds(now == in_use, format!("commands go to {now}, not {in_use}"));
    Ok(fix.flatten())
}

/// How long the radio may examine a card after it has started.
const EXAMINED: Duration = Duration::from_secs(15);

/// Whether the radio can use a card in the slot of its main unit, and one in
/// that of its operation panel (Menu 850). The first slot gets the same answer
/// again after the other one.
pub(crate) async fn usable_cards<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> Result<[bool; 2], Failure> {
    let mut usable = [false; 3];
    let slots = ["Main Unit", "Operation Panel", "Main Unit"];
    for (number, (slot, is_usable)) in slots.into_iter().zip(&mut usable).enumerate() {
        let file = folder.join(format!("before slot {number}.d750"));
        let change = Setting::SdCardSlot.to(slot)?;
        let _report = tm_d750.change_settings(file, [change]).await?;
        let mut radio = tm_d750.connect().await?;
        let started = Instant::now();
        while !*is_usable && started.elapsed() < EXAMINED {
            sleep(Duration::from_millis(250)).await;
            *is_usable = radio.get_memory_card_ready().await?;
        }
        radio.close().await?;
    }
    let [main_unit, panel, again] = usable;
    findings.holds(
        again == main_unit,
        format!("the card in the main unit: {main_unit}, then {again}"),
    );
    Ok([main_unit, panel])
}

/// The next call ends the KISS mode that a stopped program has left on. Menu
/// 984 is afterwards as it was.
pub(crate) async fn kiss_mode_begins_and_ends<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let port = Setting::KissInterface.to(interface(tm_d750)?.menu_value())?;
    let report = tm_d750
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
    let _undone = tm_d750
        .change_settings(folder.join("no kiss.d750"), report.undo())
        .await?;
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

/// A locked radio takes commands. Only a step goes nowhere, and only while the
/// frequency is locked. The radio has the locks of a new one before and
/// afterwards.
pub(crate) async fn a_locked_radio_takes_commands<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    for (lock, frequency_lock) in [("On", "On"), ("On", "Off"), ("Off", "On")] {
        let what = format!("the key lock {lock}, that of the frequency {frequency_lock}");
        let changes = [
            Setting::KeyLock.to(lock)?,
            Setting::KeyLockFrequency.to(frequency_lock)?,
        ];
        let file = folder.join(format!("before {what}.d750"));
        let _report = tm_d750.change_settings(file, changes).await?;
        let mut radio = tm_d750.connect().await?;
        prepare(&mut radio).await?;
        let stepped = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
        let is_locked = (lock, frequency_lock) == ("On", "On");
        let is_expected = match &stepped {
            Ok(_reached) => !is_locked,
            Err(Error::StepNotApplied { .. }) => is_locked,
            Err(_) => false,
        };
        findings.holds(is_expected, format!("{what}: {stepped:?}"));
        radio.close().await?;
    }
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
