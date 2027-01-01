//! Channels, lists and settings, read and changed together.

use std::error::Error as _;
use std::panic::resume_unwind;

use super::*;
use crate::error::McpError;
use crate::file::{D750File, D750Layout, UnreadFill};
use crate::memory::{AccessPointList, Channels, ChannelsError, ConfigurationError, NotRead};
use crate::protocol::channel::parse_memory_channel;
use crate::protocol::mcp::regions::REFUSED;
use crate::settings::Difference;
use crate::tm_d750::simulator::MAIN_UNIT_IS_BACK;
use crate::types::{MemoryChannelAddress, Region};

mod parts;

type ChangeResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The pages with the flags, the records and the names of the channels.
const CHANNELS: usize = 282;

/// A record as the command `ME` writes it.
const RECORD: &str = "040,0223500000,0001600000,8,8,1,0,0,1,0,0,0,2,20,20,050,0,W1AW/XYZ,2,07,0";

/// Store a channel at `address` in the memory, without a name.
pub(super) fn store_channel(
    memory: &mut Configuration,
    address: MemoryChannelAddress,
) -> ChangeResult<()> {
    let (_address, record) = parse_memory_channel(RECORD)?;
    let mut channels = Channels::read(memory)?;
    channels.set(address, record)?;
    channels.store(memory)?;
    Ok(())
}

/// Store `changes` in the memory without any check.
pub(super) fn store_settings(memory: &mut Configuration, changes: &[Change]) -> ChangeResult<()> {
    *memory = stored(memory, changes).map_err(|error| error.to_string())?;
    Ok(())
}

/// Empty every channel of `radio` as firmware 1.02 does: no band, no lockout.
fn empty_channels(radio: &TmD750<Computer>) {
    let mut machine = radio.host().machine();
    let flags = machine.memory.iter_mut().skip(0x2000).take(4 * 1138);
    for (place, byte) in flags.enumerate() {
        *byte = if matches!(place % 4, 0 | 3) { 0xFF } else { 0 };
    }
}

/// Put `bytes` into the memory of `radio`, as its menu does.
fn put(radio: &TmD750<Computer>, address: usize, bytes: &[u8]) {
    let mut machine = radio.host().machine();
    for (place, byte) in machine.memory.iter_mut().skip(address).zip(bytes) {
        *place = *byte;
    }
}

/// A radio that holds `changes` besides what it leaves the factory with.
fn with(changes: &[Change]) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let settings = Settings::new(stored(factory()?.configuration(), changes)?)?;
    Ok(found(Computer::with(&settings))?)
}

#[tokio::test]
async fn lists_and_settings_change_together_and_the_backup_takes_them_back() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    empty_channels(&radio);
    let original = memory(&radio);
    let steps_seen = watch(&mut radio);
    let louder = Setting::BeepVolume.to("Level 7")?;
    let address = MemoryChannelAddress::regular(40)?;
    let report = radio
        .change_memory(&backup, move |memory| {
            memory.change_settings([louder])?;
            store_channel(memory, address)?;
            let mut channels = Channels::read(memory)?;
            channels.set_name(address, "Simplex".parse()?);
            channels.store(memory)?;
            Ok(channels.programmed().count())
        })
        .await?;
    assert_eq!(
        report.to_string(),
        format!(
            "Menu 921 Beep Volume: Level 5 -> Level 7\n\
             Memory channels, lists or band states were changed.\n\
             What the radio held before is in {}.",
            backup.display()
        ),
        "a line for the setting and one for the channel"
    );
    assert_eq!(report.changed().len(), 1, "one setting: {report}");
    assert!(report.memory_changed(), "a channel was stored");
    assert_eq!(report.value(), &1, "what the function returned");
    assert_eq!(
        taken(&steps_seen),
        steps(EVERYTHING, true, 4),
        "the setting, and the flags, the record and the name of the channel"
    );
    let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
    assert_eq!(saved.differences(&factory()?), [], "the old settings");

    let now = radio.read_memory(&Channels::regions()).await?;
    let channel = Channels::read(&now)?.entry(address)?;
    assert_eq!(channel.name().to_string(), "Simplex", "it was stored");
    let volume = radio.read_setting(Setting::BeepVolume).await?;
    assert_eq!(volume, "Level 7", "it was stored too");
    let (flags, record, name) = (0x20A0..0x20A4, 0x46A0..0x46C8, 0x1_0280..0x1_0290);
    let others = original
        .iter()
        .zip(memory(&radio))
        .enumerate()
        .filter(|(_, (before, after))| **before != *after)
        .filter(|(place, _)| ![&flags, &record, &name].iter().any(|of| of.contains(place)));
    assert_eq!(others.count(), 1, "only the volume besides the channel");

    let _report = radio.restore(folder.file("between.d750"), &backup).await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn a_change_to_what_the_radio_holds_writes_nothing() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let report = radio
        .change_memory(folder.file("before.d750"), |memory| {
            let channels = Channels::read(memory)?;
            channels.store(memory)?;
            Ok("looked at them")
        })
        .await?;
    assert_eq!(
        report.to_string(),
        "Nothing to change: the radio holds this already.",
        "the report says so"
    );
    assert_eq!(report.changed(), [], "no setting changed");
    assert!(!report.memory_changed(), "and nothing else");
    assert_eq!(report.backup_file(), None, "nothing was worth a backup");
    assert_eq!(report.into_value(), "looked at them", "it was called");
    assert_eq!(
        taken(&steps_seen),
        steps(EVERYTHING, false, 0),
        "the radio was only read"
    );
    assert_eq!(radio.host().machine().writes(), 0, "nothing was written");
    assert_eq!(folder.files()?, 0, "there is no file");
    Ok(())
}

/// The error of the function of a call that wrote nothing, neither to the radio
/// nor to `folder`.
fn refused_by_function<'a, E: std::error::Error + 'static>(
    error: &'a TmD750Error,
    radio: &TmD750<Computer>,
    folder: &Folder,
) -> Result<&'a E, Box<dyn std::error::Error>> {
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert!(!error.needs_power_cycle(), "the session ended: {error}");
    assert_eq!(error.backup_file(), None, "{error}");
    assert_eq!(radio.host().machine().writes(), 0, "{error}");
    assert_eq!(folder.files()?, 0, "{error}");
    assert!(matches!(error.failure(), Failure::Change(_)), "{error}");
    let source = error.failure().source().ok_or("the error has a source")?;
    let text = format!("{source}; nothing was changed");
    assert_eq!(error.to_string(), text, "its text is not repeated");
    let source = source.downcast_ref();
    Ok(source.ok_or_else(|| format!("another error: {error}"))?)
}

#[tokio::test]
async fn the_error_of_the_function_arrives_as_it_was() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let backup = folder.file("before.d750");
    let address = MemoryChannelAddress::regular(40)?;
    let change = move |memory: &mut Configuration| {
        store_channel(memory, address)?;
        // A standard backup does not read them.
        Ok(AccessPointList::read(memory)?)
    };
    let error = failed(radio.change_memory(&backup, change).await)?;
    let source: &crate::memory::AccessPointError = refused_by_function(&error, &radio, &folder)?;
    assert!(
        matches!(source, crate::memory::AccessPointError::NotRead(_)),
        "what the list said: {source}"
    );
    let Failure::Change(own) = error.into_failure() else {
        return Err("it failed for another reason".into());
    };
    assert!(
        own.is::<crate::memory::AccessPointError>(),
        "a program can take it out: {own}"
    );
    let _settings = radio.read_settings().await?;
    Ok(())
}

#[tokio::test]
async fn the_memory_cannot_be_exchanged_for_another_one() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let backup = folder.file("before.d750");

    let held = factory()?.configuration().clone();
    let pages = held.pages().map(|(page, bytes)| (page, bytes.to_vec()));
    let mut identity = held.identity().clone();
    identity.radio_type = "E,2,1".parse()?;
    let other = Configuration::from_pages(identity, pages)?;
    let change = move |memory: &mut Configuration| {
        *memory = other;
        Ok(())
    };
    let error = failed(radio.change_memory(&backup, change).await)?;
    let source: &ConfigurationError = refused_by_function(&error, &radio, &folder)?;
    assert!(
        matches!(source, ConfigurationError::IdentityMismatch { .. }),
        "it is of another radio: {source}"
    );

    let part = radio.read_memory(&Channels::regions()).await?;
    let change = move |memory: &mut Configuration| {
        *memory = part;
        Ok(())
    };
    let error = failed(radio.change_memory(&backup, change).await)?;
    let source: &ConfigurationError = refused_by_function(&error, &radio, &folder)?;
    assert!(
        matches!(source, ConfigurationError::NotRead(_)),
        "it is only a part: {source}"
    );
    Ok(())
}

#[tokio::test]
async fn a_setting_is_refused_as_in_a_list_of_changes() -> TestResult {
    let folder = Folder::new()?;
    let calls = Setting::Vox.to("On (AF)")?;
    let calls_in_pm1 = [calls.clone().in_profile(Profile::Pm1).allow_transmit()];
    let terminal = Setting::DvGatewayMode.to("Terminal Mode")?;
    for (before, changes) in [
        (&[][..], vec![calls]),
        (&[], vec![Setting::UsbFunction.to("Mass Storage")?]),
        (&[], vec![terminal.in_profile(Profile::Pm3)]),
        (&[], vec![Setting::PriorityScan.to("On")?]),
        (&[], vec![Setting::AprsStoppedSpeed.to(3)?]),
        (&[], vec![Setting::PmAutoStore.to("Off")?]),
        (&calls_in_pm1, vec![Setting::ActiveProfile.to("PM1")?]),
    ] {
        let mut radio = with(before)?;
        let backup = folder.file("before.d750");
        let expected = failed(radio.change_settings(&backup, changes.clone()).await)?;
        let change = move |memory: &mut Configuration| store_settings(memory, &changes);
        let error = failed(radio.change_memory(&backup, change).await)?;
        assert!(
            matches!(error.failure(), Failure::Refused(_)),
            "it is the setting that is refused: {error}"
        );
        assert_eq!(error.to_string(), expected.to_string(), "the same words");
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert!(!error.needs_power_cycle(), "the session ended: {error}");
        assert_eq!(radio.host().machine().writes(), 0, "{error}");
    }
    assert_eq!(folder.files()?, 0, "nothing was worth a backup");
    Ok(())
}

#[tokio::test]
async fn a_byte_that_no_setting_accepts_is_refused() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    for (address, message) in [
        (
            0x5_0547,
            "Menu 980 USB Function accepts COM+AF In/Out or Mass Storage; \
             nothing was changed",
        ),
        (
            0x4_F009,
            "the profile in use is stored as 9; PM Off and PM1 to PM5 are 0 to 5; \
             nothing was changed",
        ),
    ] {
        let place = Region::new(address, address + 1)?;
        let change = move |memory: &mut Configuration| {
            memory.bytes_mut(place)?.fill(9);
            Ok(())
        };
        let error = failed(radio.change_memory(folder.file("a.d750"), change).await)?;
        assert_eq!(error.to_string(), message, "what is wrong with it");
        assert!(!error.needs_power_cycle(), "the session ended: {error}");
    }
    assert_eq!(radio.host().machine().writes(), 0, "nothing was written");
    assert_eq!(folder.files()?, 0, "nothing was worth a backup");
    Ok(())
}

/// The menu of the radio stores a space after a callsign, a comma in its memo
/// and an empty Reply To.
#[tokio::test]
async fn a_profile_is_copied_with_the_texts_that_the_radio_stored() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    put(&radio, 0x5_0004, b"N0CALL \0a,\xE9\0");
    put(&radio, 0x5_09F5, &[0; 9]);
    let original = memory(&radio);
    let backup = folder.file("before.d750");
    let report = radio
        .change_memory(&backup, |memory| {
            Ok(memory.copy_profile(Profile::PmOff, Profile::Pm1)?)
        })
        .await?;
    let changed: Vec<String> = report.changed().iter().map(ToString::to_string).collect();
    assert_eq!(
        changed,
        [
            "Menu 562 APRS Auto Reply To in PM1: \"*\" -> \"\"",
            "Menu 610 DV My Callsign 1 in PM1: \"\" -> \"N0CALL \"",
            "Menu 610 DV My Callsign 1 Memo in PM1: \"\" -> \"a,\u{e9}\"",
        ]
    );
    let _report = radio.restore(folder.file("between.d750"), &backup).await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// PM Off has no Auto PM Store (Menu 240). The menu of the other profiles shows
/// it.
#[tokio::test]
async fn a_copy_from_or_to_pm_off_leaves_auto_pm_store_as_it_is() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = with(&[
        Setting::PmAutoStore.to("Off")?.in_profile(Profile::Pm3),
        Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
    ])?;
    let mut copies = Vec::new();
    for (from, to) in [
        (Profile::Pm3, Profile::PmOff),
        (Profile::Pm1, Profile::Pm3),
        (Profile::PmOff, Profile::Pm1),
        (Profile::Pm3, Profile::Pm2),
    ] {
        let backup = folder.file(&format!("{from} to {to}.d750"));
        let copy = move |memory: &mut Configuration| Ok(memory.copy_profile(from, to)?);
        let report = radio.change_memory(backup, copy).await?;
        let changed = report.changed().iter();
        let changed = changed.filter(|difference| difference.setting() != Setting::PowerOnMessage);
        copies.push(changed.map(ToString::to_string).collect::<Vec<_>>());
    }
    assert_eq!(
        copies,
        [
            vec!["Menu 920 Beep: On -> Off"],
            vec![
                "Menu 240 Auto PM Store in PM3: Off -> On",
                "Menu 920 Beep in PM3: Off -> On",
            ],
            vec!["Menu 920 Beep in PM1: On -> Off"],
            vec![],
        ]
    );
    Ok(())
}

/// The default of TX Inhibit is Off, and the radio can transmit then. The other
/// defaults that a change alone needs a permission for do nothing in a profile
/// that was reset.
#[tokio::test]
async fn a_profile_is_reset_once_it_may_transmit() -> TestResult {
    let folder = Folder::new()?;
    let changed = [
        Setting::Beep.to("Off")?,
        Setting::PowerOnMessage.to("HI")?,
        Setting::AprsBeaconMethod.to("Manual")?,
        Setting::AprsObject1Method.to("Off")?,
        Setting::RemoteAnswerBack.to("Off")?,
    ]
    .map(|change| change.in_profile(Profile::Pm3));
    let inhibit = Setting::TxInhibit.to("On")?.in_profile(Profile::Pm3);
    let mut radio = with(&[changed.as_slice(), &[inhibit]].concat())?;
    let reset = |memory: &mut Configuration| Ok(memory.reset_profile(Profile::Pm3)?);
    let original = memory(&radio);

    let refused = failed(radio.change_memory(folder.file("a.d750"), reset).await)?;
    assert!(
        refused.to_string().contains("TX Inhibit"),
        "the setting that is in the way: {refused}"
    );
    assert!(memory(&radio) == original, "nothing was written");

    let off = Setting::TxInhibit.to("Off")?.in_profile(Profile::Pm3);
    let report = radio
        .change_memory(folder.file("b.d750"), move |memory| {
            memory.reset_profile(Profile::Pm3)?;
            memory.change_settings([off.allow_transmit()])?;
            Ok(())
        })
        .await?;
    let changed: Vec<String> = report.changed().iter().map(ToString::to_string).collect();
    assert_eq!(
        changed,
        [
            "Menu 110 TX Inhibit in PM3: On -> Off",
            "Menu 510 APRS Beacon Method in PM3: Manual -> Auto",
            "Menu 516 APRS Object 1 Method in PM3: Off -> Temp.",
            "Menu 902 Power-on Message in PM3: \"HI\" -> \"PM 3\"",
            "Menu 920 Beep in PM3: Off -> On",
            "Menu 949 Remote Answer Back in PM3: Off -> On",
        ]
    );
    Ok(())
}

/// PM Off can hold any byte at the place of Auto PM Store.
#[tokio::test]
async fn a_reset_of_pm_off_leaves_auto_pm_store_as_it_is() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = with(&[Setting::Beep.to("Off")?])?;
    put(&radio, 0x5_1418, &[0]);
    let reset = |memory: &mut Configuration| Ok(memory.reset_profile(Profile::PmOff)?);
    let report = radio.change_memory(folder.file("a.d750"), reset).await?;
    let changed: Vec<String> = report.changed().iter().map(ToString::to_string).collect();
    assert_eq!(changed, ["Menu 920 Beep: Off -> On"]);
    assert_eq!(memory(&radio).get(0x5_1418), Some(&0));
    Ok(())
}

/// DV Data Mode is one setting for all profiles, but each has its own port for
/// it (Menu 985). The default is that of the main unit.
#[tokio::test]
async fn a_reset_that_moves_the_dv_data_has_to_be_allowed() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = with(&[
        Setting::DvDataMode.to("On")?,
        Setting::DvInterface.to("Bluetooth")?,
        Setting::DvInterface
            .to("USB (Panel)")?
            .in_profile(Profile::Pm3),
    ])?;
    let original = memory(&radio);
    let reset = |memory: &mut Configuration| Ok(memory.reset_profile(Profile::Pm3)?);
    let refused = failed(radio.change_memory(folder.file("a.d750"), reset).await)?;
    let is_named = refused.to_string().contains("Menu 985");
    assert!(
        is_named && refused.to_string().contains("allow_transmit"),
        "{refused}"
    );
    assert!(memory(&radio) == original, "nothing was written");

    let moved = Setting::DvInterface.to("USB (Main Unit)")?;
    let moved = moved.in_profile(Profile::Pm3).allow_transmit();
    let report = radio
        .change_memory(folder.file("b.d750"), move |memory| {
            memory.reset_profile(Profile::Pm3)?;
            memory.change_settings([moved])?;
            Ok(())
        })
        .await?;
    assert_eq!(report.changed().len(), 1, "{report}");
    Ok(())
}

/// With the default, the beacons are sent as soon as somebody turns on APRS
/// mode. Only a profile that was reset, or is a copy of one, may get it without
/// a permission, because that mode is off there.
#[tokio::test]
async fn a_copy_takes_the_permissions_of_a_reset_along() -> TestResult {
    let folder = Folder::new()?;
    let manual = Setting::AprsBeaconMethod.to("Manual")?;
    let mut radio = with(&[
        manual.clone().in_profile(Profile::Pm1),
        manual.in_profile(Profile::Pm3),
    ])?;
    let original = memory(&radio);

    let over_a_reset = |memory: &mut Configuration| {
        memory.reset_profile(Profile::Pm3)?;
        memory.copy_profile(Profile::Pm2, Profile::Pm3)?;
        Ok(())
    };
    let refused = failed(
        radio
            .change_memory(folder.file("a.d750"), over_a_reset)
            .await,
    )?;
    assert!(refused.to_string().contains("Menu 510"), "{refused}");
    assert!(memory(&radio) == original, "nothing was written");

    let of_a_reset = |memory: &mut Configuration| {
        memory.reset_profile(Profile::Pm3)?;
        memory.copy_profile(Profile::Pm3, Profile::Pm1)?;
        Ok(())
    };
    let report = radio
        .change_memory(folder.file("b.d750"), of_a_reset)
        .await?;
    let changed: Vec<String> = report.changed().iter().map(ToString::to_string).collect();
    assert_eq!(
        changed,
        [
            "Menu 510 APRS Beacon Method in PM1: Manual -> Auto",
            "Menu 510 APRS Beacon Method in PM3: Manual -> Auto",
        ]
    );
    Ok(())
}

/// The permission is for one setting, profile and value, and it does not matter
/// what stored the value.
#[tokio::test]
async fn a_copied_value_is_allowed_by_a_change_to_it() -> TestResult {
    let folder = Folder::new()?;
    let vox = Setting::Vox.to("On (AF)")?;
    let address = Setting::ReflectorHostsUrl.to("'http://example.com/a?b&c'")?;
    let mut radio = with(&[vox.clone(), address.clone()])?;
    let original = memory(&radio);
    let elsewhere = vox.clone().in_profile(Profile::Pm2).allow_all();
    let other_value = Setting::Vox.to("Off")?.in_profile(Profile::Pm3).allow_all();
    let [vox, address] = [vox, address].map(|change| change.in_profile(Profile::Pm3));
    // Each of them with the permissions of the others.
    let vox_for_others = vox.clone().allow_disconnect().allow_shell_commands();
    let address_for_others = address.clone().allow_disconnect().allow_transmit();
    let (vox, address) = (vox.allow_transmit(), address.allow_shell_commands());
    for (number, allowed, refused) in [
        (0, vec![], "allow_transmit"),
        (1, vec![vox.clone()], "allow_shell_commands"),
        (2, vec![address.clone(), elsewhere], "allow_transmit"),
        (3, vec![address.clone(), other_value], "allow_transmit"),
        (4, vec![address.clone(), vox_for_others], "allow_transmit"),
        (
            5,
            vec![vox.clone(), address_for_others],
            "allow_shell_commands",
        ),
    ] {
        let change = move |memory: &mut Configuration| {
            memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
            memory.change_settings(allowed)?;
            memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
            Ok(())
        };
        let backup = folder.file(&format!("{number}.d750"));
        let error = failed(radio.change_memory(backup, change).await)?;
        assert!(error.to_string().contains(refused), "{number}: {error}");
        assert!(memory(&radio) == original, "{number}: {error}");
    }

    // Two calls add up, and each may come before or after the copy.
    let report = radio
        .change_memory(folder.file("both.d750"), move |memory| {
            memory.change_settings([vox])?;
            memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
            memory.change_settings([address])?;
            Ok(())
        })
        .await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    let expected = [Setting::Vox, Setting::ReflectorHostsUrl];
    assert_eq!(changed, expected, "{report}");
    Ok(())
}

/// Both modes take the port of the main unit, which this computer uses. Only
/// the call knows that DV Data Mode does.
#[tokio::test]
async fn the_port_in_use_is_given_away_when_that_is_allowed() -> TestResult {
    let folder = Folder::new()?;
    let data = vec![Setting::DvDataMode.to("On")?.allow_transmit()];
    let terminal = vec![
        Setting::DvGatewayInterface.to("USB (Main Unit)")?,
        Setting::DvGatewayMode.to("Terminal Mode")?,
    ];
    for (name, changes) in [("data", data), ("terminal", terminal)] {
        let mut radio = fresh()?;
        let original = memory(&radio);
        let allowed: Vec<Change> = changes
            .iter()
            .cloned()
            .map(Change::allow_disconnect)
            .collect();
        let backup = folder.file(name);
        let change = move |memory: &mut Configuration| Ok(memory.change_settings(changes)?);
        let error = failed(radio.change_memory(&backup, change).await)?;
        assert!(error.to_string().contains("allow_disconnect"), "{error}");
        assert!(memory(&radio) == original, "{name}: {error}");

        let count = allowed.len();
        let steps_seen = watch(&mut radio);
        let change = move |memory: &mut Configuration| Ok(memory.change_settings(allowed)?);
        let report = radio.change_memory(&backup, change).await?;
        assert_eq!(report.changed().len(), count, "{name}: {report}");
        assert!(
            !taken(&steps_seen).contains(&SessionStep::Restarting),
            "{name}: it does not wait for a port that takes no commands"
        );
    }
    Ok(())
}

#[tokio::test]
async fn priority_scan_keeps_its_channel() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let scan = Setting::PriorityScan.to("On")?.in_profile(Profile::Pm2);
    let report = radio
        .change_memory(folder.file("both.d750"), move |memory| {
            store_settings(memory, &[scan])?;
            store_channel(memory, MemoryChannelAddress::Priority)
        })
        .await?;
    assert_eq!(
        report.changed().len(),
        1,
        "the channel comes with it: {report}"
    );

    let clear = |memory: &mut Configuration| {
        let mut channels = Channels::read(memory)?;
        channels.clear(MemoryChannelAddress::Priority);
        channels.store(memory)?;
        Ok(())
    };
    let error = failed(radio.change_memory(folder.file("clear.d750"), clear).await)?;
    assert_eq!(
        error.to_string(),
        "PM2: Priority Scan (Menu 134) needs a frequency in the channel Pri; \
         nothing was changed",
        "a profile would watch an empty channel"
    );
    let off = Setting::PriorityScan.to("Off")?.in_profile(Profile::Pm2);
    let _report = radio
        .change_memory(folder.file("off.d750"), move |memory| {
            store_settings(memory, &[off])?;
            clear(memory)
        })
        .await?;
    let now = radio.read_settings().await?;
    let scan = now.get_in(Setting::PriorityScan, Profile::Pm2);
    assert!(scan.is_off(), "both are gone: {scan}");
    Ok(())
}

#[tokio::test]
async fn a_break_while_the_memory_is_written_leaves_the_backup() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    set_fault(&radio, Fault::BreakAfterWrites(1));
    let address = MemoryChannelAddress::regular(40)?;
    let change = move |memory: &mut Configuration| store_channel(memory, address);
    let error = failed(radio.change_memory(&backup, change).await)?;
    assert_eq!(error.written(), Written::Partly, "one page of two: {error}");
    assert!(error.needs_power_cycle(), "the radio waits for a page");
    assert_eq!(error.backup_file(), Some(backup.as_path()), "{error}");
    assert_eq!(error.undo(), [], "only the backup takes it back");
    let saved = D750File::from_bytes(&std::fs::read(&backup)?)?;
    let saved = Configuration::from_d750(&saved)?;
    let before = factory()?;
    assert_eq!(
        before.configuration().replacements(&saved)?,
        [],
        "it holds the memory from before"
    );
    Ok(())
}

#[tokio::test]
async fn a_list_that_changed_in_the_meantime_is_left_alone() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    // The page with the record of channel 040.
    set_fault(&radio, Fault::Changes(0x4600));
    let address = MemoryChannelAddress::regular(40)?;
    let change = move |memory: &mut Configuration| store_channel(memory, address);
    let error = failed(
        radio
            .change_memory(folder.file("before.d750"), change)
            .await,
    )?;
    assert!(
        matches!(error.failure(), Failure::MemoryChanged { page: 0x4600 }),
        "the record is another one now: {error}"
    );
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert_eq!(radio.host().machine().writes(), 0, "not even the flags");
    Ok(())
}

#[tokio::test]
async fn a_taken_name_for_the_backup_is_refused_first() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("taken.d750");
    std::fs::write(&backup, "mine")?;
    let mut radio = fresh()?;
    let change = |_: &mut Configuration| -> ChangeResult<()> { Err("it was called".into()) };
    let error = failed(radio.change_memory(&backup, change).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(opens_and_closes(&radio), (0, 0), "the radio is left alone");
    assert_eq!(std::fs::read_to_string(&backup)?, "mine", "so is the file");
    Ok(())
}

#[tokio::test]
async fn a_function_that_panics_leaves_the_radio_in_order() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    let mut computer = radio.host().clone();
    let panics = |_: &mut Configuration| -> ChangeResult<()> { resume_unwind(Box::new("a bug")) };
    let call = tokio::spawn(async move { radio.change_memory(backup, panics).await.is_ok() });
    let panic = call.await.err().ok_or("the call has to panic too")?;
    let panic = panic.into_panic();
    assert_eq!(panic.downcast_ref(), Some(&"a bug"), "with the same value");

    assert_eq!(computer.machine().writes(), 0, "nothing was written");
    assert_eq!(folder.files()?, 0, "nothing was worth a backup");
    // The radio starts again.
    computer.wait(MAIN_UNIT_IS_BACK).await;
    let gain = found(computer)?.read_setting(Setting::VoxGain).await?;
    assert_eq!(gain, "4", "the radio has left programming mode");
    Ok(())
}

#[tokio::test]
async fn a_part_of_the_memory_is_read_by_itself() -> TestResult {
    let mut radio = fresh()?;
    empty_channels(&radio);
    let steps_seen = watch(&mut radio);
    // A radio with a firmware that cannot be written, and in a mode that a session
    // leaves alone, can be read too.
    radio.host().machine().firmware = "1.00";
    radio.host().machine().set_gateway(2);
    let memory = radio.read_memory(&Channels::regions()).await?;
    assert_eq!(taken(&steps_seen), steps(CHANNELS, false, 0), "no more");
    assert_eq!(
        Channels::read(&memory)?.programmed().count(),
        0,
        "all empty"
    );
    assert!(!memory.is_standard(), "the rest was not read");
    assert_eq!(memory.identity().firmware.to_string(), "1.00", "who it is");

    // Two bytes of one page and one of the next.
    let bytes = [
        Region::new(0x2001, 0x2002)?,
        Region::new(0x20F0, 0x20F1)?,
        Region::new(0x2100, 0x2101)?,
    ];
    let memory = radio.read_memory(&bytes).await?;
    let pages: Vec<Region> = memory.pages().map(|(page, _)| page.region()).collect();
    assert_eq!(
        pages,
        [Region::new(0x2000, 0x2100)?, Region::new(0x2100, 0x2200)?],
        "each page once and whole"
    );
    let missing = Channels::read(&memory).err().ok_or("they were not read")?;
    let start = Region::new(0x2000, 0x31C8)?;
    assert!(
        matches!(missing, ChannelsError::NotRead(NotRead { region }) if region == start),
        "what is missing: {missing}"
    );
    Ok(())
}

#[tokio::test]
async fn what_the_radio_refuses_to_send_is_not_asked_for() -> TestResult {
    let mut radio = fresh()?;
    for region in REFUSED {
        let regions = [Region::new(8, 48)?, region];
        let error = failed(radio.read_memory(&regions).await)?;
        assert!(
            matches!(
                error.failure(),
                Failure::Radio(Error::Mcp(McpError::PageNotReadable { .. }))
            ),
            "{error}"
        );
        assert!(!error.needs_power_cycle(), "{error}");
    }
    assert_eq!(radio.host().machine().opens, 0, "the radio is left alone");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_refuses_a_part_goes_on() -> TestResult {
    let mut radio = fresh()?;
    set_fault(&radio, Fault::Refuses(0x5_1200));
    let devices = crate::memory::PairedDeviceList::regions();
    let error = failed(radio.read_memory(&devices).await)?;
    let refused = McpError::Refused {
        address: 0x5_1200,
        len: 256,
    };
    assert_eq!(error.to_string(), format!("{refused}; nothing was changed"));
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert!(!error.needs_power_cycle(), "the session ended in order");
    let _settings = radio.read_settings().await?;
    Ok(())
}
