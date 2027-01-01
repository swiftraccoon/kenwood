//! [`TmD750`], which has one call for each task, resets, and a status that is
//! followed.

use std::time::Duration;

use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::{
    AccessPoint, AccessPointList, AccessPointSecurity, ChannelEdit, MemoryGroup, PairedDeviceList,
};
use kenwood_tmd750::settings::{Difference, Settings};
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{
    Band, CatMemoryChannelRecord, ChannelTone, ChannelTransmit, DstarCallsignEntry,
    DstarCallsignText, DstarSlot, Frequency, MemoryChannelAddress, OffsetFrequency, PowerLevel,
    ResetKind, SquelchLevel, StoredChannel, ToneCode, ToneMode, VolumeLevel,
};
use kenwood_tmd750::{
    Channels, Configuration, LiveStatus, MemoryPart, Profile, Setting, StartupPicture, StatusEvent,
};
use tmd750_emu::radio::{Connection, Port};

use super::support::{
    Failure, TestResult, connect, differences, find_radio, read_memory, switch_off_and_on,
    switch_on,
};
use crate::checks::records::plain;

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn changes_are_undone_and_a_backup_is_restored() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut radio = find_radio(&emulated).await?;
    let settings = radio.read_settings().await?;
    let changes = [
        Setting::PowerOnMessage.to("W1AW")?,
        Setting::Beep.to("Off")?,
        Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
    ];

    let report = radio
        .change_settings(file("before.d750"), changes.clone())
        .await?;
    assert_eq!(report.changed().len(), changes.len(), "{report}");
    let found = radio.read_settings().await?;
    assert_eq!(settings.differences(&found), report.changed(), "changed");
    let beep = radio.read_setting(Setting::Beep).await?;
    assert!(beep.is_off(), "the beep is {beep}");

    let _report = radio
        .change_settings(file("between.d750"), report.undo())
        .await?;
    let undone = radio.read_settings().await?;
    assert_eq!(settings.differences(&undone), [], "undone");

    let _report = radio.change_settings(file("again.d750"), changes).await?;
    let report = radio
        .restore(file("changed.d750"), file("before.d750"))
        .await?;
    assert_eq!(report.kept(), [], "nothing is held back");
    let restored = radio.read_settings().await?;
    assert_eq!(settings.differences(&restored), [], "restored");
    drop(radio);
    assert!(
        read_memory(&emulated).await? == memory,
        "every byte is as before"
    );
    Ok(())
}

/// The operation panel may run a part of such an address as a command.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_address_with_a_command_is_stored_only_when_allowed() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let mut radio = find_radio(&switch_on()?).await?;
    let settings = radio.read_settings().await?;
    let setting = Setting::ReflectorHostsUrl;
    let address = setting
        .to("'http://example.com/a?b&c'")?
        .in_profile(Profile::Pm4);
    let refused = radio
        .change_settings(file("refused.d750"), [address.clone()])
        .await;
    let error = refused.err().ok_or("it has to be allowed")?;
    assert!(
        error.to_string().contains("Change::allow_shell_commands"),
        "{error}"
    );

    let allowed = address.clone().allow_shell_commands();
    let _report = radio
        .change_memory(file("before.d750"), move |memory| {
            Ok(memory.change_settings([allowed])?)
        })
        .await?;
    let found = radio.read_settings().await?;
    assert_eq!(found.get_in(setting, Profile::Pm4), *address.value());
    let _saved = radio.back_up(file("with it.d750")).await?;
    let _report = radio
        .restore(file("between.d750"), file("before.d750"))
        .await?;

    let report = radio
        .restore(file("changed.d750"), file("with it.d750"))
        .await?;
    let kept: Vec<Setting> = report.kept().iter().map(Difference::setting).collect();
    assert_eq!(kept, [setting], "{report}");
    let restored = radio.read_settings().await?;
    assert_eq!(settings.differences(&restored), [], "as before");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_and_a_setting_are_changed_in_one_call() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = find_radio(&emulated).await?;

    let address = MemoryChannelAddress::regular(CHANNEL)?;
    let mut record = CatMemoryChannelRecord::from_channel(plain(146_940_000)?, true);
    let tone = ToneCode::from_decihertz(885).ok_or("88.5 Hz")?;
    let minus = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
    let edit = ChannelEdit {
        source: Some(StoredChannel::from_cat_record(&record)?),
        transmit: Some(minus),
        tone: Some(ChannelTone::Ctcss(tone)),
        scan_lockout: Some(true),
        name: Some("Club".parse()?),
        group: Some(MemoryGroup::new(17)?),
        ..ChannelEdit::default()
    };
    record.channel.set_transmit(minus);
    record.channel.tone_mode = ToneMode::Ctcss;
    record.channel.ctcss_code = tone;
    let quiet = Setting::Beep.to("Off")?;
    let report = radio
        .change_memory(file("before.d750"), move |memory| {
            let mut channels = Channels::read(memory)?;
            channels.edit(address, &edit)?;
            channels.store(memory)?;
            memory.change_settings([quiet])?;
            Ok(channels.programmed().count())
        })
        .await?;
    assert_eq!(report.changed().len(), 1, "one setting: {report}");
    assert!(report.memory_changed(), "{report}");
    let programmed = *report.value();

    drop(radio);
    let emulated = switch_off_and_on(emulated)?;
    let mut radio = find_radio(&emulated).await?;
    let mut control = radio.connect().await?;
    assert_eq!(
        control.get_memory_channel(address).await?,
        Some(record),
        "the radio reads the channel as it was sent"
    );
    drop(control);
    assert!(radio.read_setting(Setting::Beep).await?.is_off(), "quiet");
    let memory = radio.read_memory(&Channels::regions()).await?;
    let channels = Channels::read(&memory)?;
    let entry = channels.entry(address)?;
    assert_eq!(entry.name().text(), "Club");
    assert_eq!(entry.flag().group(), 17);
    assert_eq!(channels.programmed().count(), programmed, "no other");

    let _report = radio
        .restore(file("changed.d750"), file("before.d750"))
        .await?;
    drop(radio);
    let restored = read_memory(&emulated).await?;
    let differences = differences(&before, &restored)?;
    assert_eq!(differences, Vec::<String>::new(), "as before");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_backup_with_the_networks_reads_the_last_one_after_a_restart() -> TestResult {
    let files = tempfile::tempdir()?;
    let networks = [MemoryPart::AccessPoints];
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let network = AccessPoint::new("Example", AccessPointSecurity::Wpa2Psk, "test only")?;
    let saved = network.clone();
    let _report = radio
        .change_memory_with(files.path().join("before.d750"), &networks, move |memory| {
            let mut list = AccessPointList::read(memory)?;
            list.set(6, saved)?;
            list.store(memory)?;
            Ok(())
        })
        .await?;
    drop(radio);
    let emulated = switch_off_and_on(emulated)?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let report = radio
        .backup_mcp_with_parts_until_exit(
            Some(Interface::PanelUsb),
            &networks,
            || false,
            |_| async {},
        )
        .await;
    assert!(
        report.has_complete_configuration(),
        "standard pages and exit"
    );
    assert!(
        report.has_complete(MemoryPart::AccessPoints),
        "all Wi-Fi pages"
    );
    let list = AccessPointList::read(&Configuration::from_backup(&report)?)?;
    assert_eq!(list.get(6), Some(&network), "last slot on the short page");
    assert_eq!(list.len(), 1, "other slots");
    Ok(())
}

/// Read the lists directly, including the ones a standard backup leaves out.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_lists_that_a_backup_leaves_out_are_read() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let regions = [
        PairedDeviceList::regions(),
        AccessPointList::regions(),
        AprsStations::regions(),
        AprsMessages::regions(),
        RxHistory::regions(),
    ];
    let memory = radio.read_memory(&regions.concat()).await?;
    let devices = PairedDeviceList::read(&memory)?;
    assert!(devices.is_empty(), "no paired device");
    let networks = AccessPointList::read(&memory)?;
    assert!(networks.is_empty(), "no network");
    assert_eq!(networks.unreadable().count(), 0, "each slot can be read");
    assert!(AprsStations::read(&memory)?.is_empty(), "no station");
    assert!(AprsMessages::read(&memory)?.is_empty(), "no message");
    assert!(RxHistory::read(&memory)?.is_empty(), "no received call");
    let settings = radio.read_settings().await?;
    assert_eq!(settings.identity(), memory.identity(), "it still answers");
    Ok(())
}

/// A picture in which every point has another color than its neighbors.
fn picture(first: u32) -> Result<StartupPicture, Failure> {
    let points = StartupPicture::WIDTH * StartupPicture::HEIGHT;
    let pixels: Vec<u8> = (first..first + points)
        .flat_map(|number| {
            let [red, green, blue, _] = number.wrapping_mul(0x9E37_79B9).to_le_bytes();
            [red, green, blue]
        })
        .collect();
    Ok(StartupPicture::from_rgb(&pixels)?)
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_profile_keeps_its_start_up_picture() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let (first, second) = (picture(0)?, picture(1_000_000)?);
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let black = radio.read_startup_picture().await?;
    let report = radio
        .change_startup_picture(file("old.bmp"), &first)
        .await?;
    assert!(report.picture_changed(), "{report}");
    let _report = radio
        .change_startup_picture_in(Profile::Pm5, file("old-5.bmp"), &second)
        .await?;
    let old = StartupPicture::from_bmp(&std::fs::read(file("old.bmp"))?)?;
    assert!(old == black, "the file holds the old picture");

    drop(radio);
    let emulated = switch_off_and_on(emulated)?;
    let mut radio = find_radio(&emulated).await?;
    assert!(radio.read_startup_picture().await? == first, "PM Off");
    let stored = radio.read_startup_picture_in(Profile::Pm5).await?;
    assert!(stored == second, "PM5");
    let untouched = radio.read_startup_picture_in(Profile::Pm4).await?;
    assert!(untouched == black, "PM4");
    let settings = radio.read_settings().await?;
    for (profile, is_on) in [
        (Profile::PmOff, true),
        (Profile::Pm4, false),
        (Profile::Pm5, true),
    ] {
        let shown = settings.get_in(Setting::CustomStartupScreen, profile);
        assert_eq!(shown.is_on(), is_on, "{profile}: {shown}");
    }
    Ok(())
}

/// What a radio holds that was changed in many ways and then reset.
struct AfterReset {
    /// The memory of the radio when it was new.
    new: Configuration,
    memory: Configuration,
    settings: Settings,
    frequency: Frequency,
    callsign: String,
}

/// A frequency that is not the one of a new radio.
const TUNED: u32 = 146_520_000;
/// The channel that is stored.
const CHANNEL: u16 = 5;

impl AfterReset {
    fn has_channel(&self) -> Result<bool, Failure> {
        let channels = Channels::read(&self.memory)?;
        let entry = channels.entry(MemoryChannelAddress::regular(CHANNEL)?)?;
        Ok(entry.record().is_some())
    }
}

/// Change a new radio, and reset it.
async fn reset(kind: ResetKind) -> Result<AfterReset, Failure> {
    let files = tempfile::tempdir()?;
    let slot = DstarSlot::new(2)?;
    let emulated = switch_on()?;
    let new = read_memory(&emulated).await?;
    let mut tm_d750 = find_radio(&emulated).await?;
    let _report = tm_d750
        .change_settings(
            files.path().join("new.d750"),
            [
                Setting::Beep.to("Off")?,
                Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
            ],
        )
        .await?;
    let mut radio = tm_d750.connect().await?;
    radio.set_frequency(Band::A, Frequency::new(TUNED)?).await?;
    let record = radio.get_channel_record(Band::A).await?;
    let record = CatMemoryChannelRecord::from_channel(record, false);
    let _stored = radio
        .write_memory_channel(MemoryChannelAddress::regular(CHANNEL)?, record)
        .await?;
    let callsign = DstarCallsignText {
        callsign: "W1AW".into(),
        memo: "D750".into(),
    };
    radio
        .set_dstar_callsign(&DstarCallsignEntry::new(slot, callsign)?)
        .await?;
    radio.reset(kind).await?;
    drop(radio);

    // It waits until the radio has started again.
    let settings = tm_d750.read_settings().await?;
    let mut radio = tm_d750.connect().await?;
    let frequency = radio.get_frequency(Band::A).await?;
    let callsign = radio.get_dstar_callsign(slot).await?;
    let callsign = callsign.callsign().to_owned();
    drop(radio);
    Ok(AfterReset {
        new,
        memory: read_memory(&emulated).await?,
        settings,
        frequency,
        callsign,
    })
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_vfo_reset_keeps_settings_and_channels() -> TestResult {
    let after = reset(ResetKind::Vfo).await?;
    assert_ne!(after.frequency.as_hz(), TUNED, "the VFO is reset");
    assert!(after.settings.get(Setting::Beep).is_off(), "the settings");
    assert_eq!(after.callsign, "W1AW", "the callsigns");
    assert!(after.has_channel()?, "the channels");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_partial_reset_keeps_the_channels() -> TestResult {
    let after = reset(ResetKind::Partial).await?;
    assert_ne!(after.frequency.as_hz(), TUNED, "the VFO is reset");
    let beep = after.settings.get_in(Setting::Beep, Profile::Pm3);
    assert!(beep.is_on(), "the settings of every profile");
    assert_eq!(after.callsign, "", "the callsigns");
    assert!(after.has_channel()?, "the channels");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_full_reset_makes_the_radio_new() -> TestResult {
    let after = reset(ResetKind::Full).await?;
    assert!(!after.has_channel()?, "the channels");
    let differences = differences(&after.new, &after.memory)?;
    assert_eq!(differences, Vec::<String>::new(), "as in a new radio");
    Ok(())
}

/// The next change, which comes within ten seconds.
async fn next(live: &mut LiveStatus<Connection>) -> Result<StatusEvent, Failure> {
    let found = tokio::time::timeout(Duration::from_secs(10), live.next()).await?;
    Ok(found.ok_or("the connection is lost")??)
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_status_shows_what_others_change() -> TestResult {
    let emulated = switch_on()?;
    let mut usb = connect(&emulated, Port::PanelUsb).await?;
    let bluetooth = connect(&emulated, Port::Bluetooth).await?;
    let mut live = bluetooth.watch().await?;
    let quiet = tokio::time::timeout(Duration::from_secs(5), live.next()).await;
    assert!(quiet.is_err(), "nothing has changed: {quiet:?}");

    let from = live.status().band(Band::A).frequency();
    let to = Frequency::new(TUNED)?;
    usb.set_frequency(Band::A, to).await?;
    let band = Band::A;
    let expected = StatusEvent::Frequency { band, from, to };
    assert_eq!(next(&mut live).await?, expected, "by command");

    let from = live.status().band(Band::B).power();
    let to = PowerLevel::Low;
    usb.set_power_level(Band::B, to).await?;
    let band = Band::B;
    let expected = StatusEvent::Power { band, from, to };
    assert_eq!(next(&mut live).await?, expected, "by command");

    let from = live.status().band(Band::B).squelch();
    let to = SquelchLevel::new(17)?;
    emulated.turn_squelch_knob(Band::B, to)?;
    let expected = StatusEvent::Squelch { band, from, to };
    assert_eq!(next(&mut live).await?, expected, "at the radio");

    let from = live.status().band(Band::B).volume();
    let to = VolumeLevel::new(99)?;
    emulated.turn_volume_knob(Band::B, to)?;
    let expected = StatusEvent::Volume { band, from, to };
    assert_eq!(next(&mut live).await?, expected, "at the radio");

    let _storage = emulated.power_off()?;
    let lost = live.next().await;
    assert!(matches!(lost, Some(Err(_))), "one error: {lost:?}");
    let end = live.next().await;
    assert!(end.is_none(), "then nothing more: {end:?}");
    Ok(())
}
