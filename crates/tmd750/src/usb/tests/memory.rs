use std::error::Error as _;
use std::panic::resume_unwind;

use super::*;
use crate::memory::{
    AccessPoint, AccessPointError, AccessPointSecurity, ChannelNameText, Channels, ChannelsError,
    ConfigurationError, NotRead,
};
use crate::protocol::channel::parse_memory_channel;
use crate::protocol::mcp::regions::{ACCESS_POINT_LIST, REFUSED};
use crate::types::{MemoryChannelAddress, Region};
use crate::usb::simulator::MAIN_UNIT_IS_BACK;

type ChangeResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The pages with the flags, the records and the names of the channels.
const CHANNELS: usize = 282;

/// A record as the command `ME` writes it.
const RECORD: &str = "040,0223500000,0001600000,8,8,1,0,0,1,0,0,0,2,20,20,050,0,W1AW/XYZ,2,07,0";

/// Store a channel at `address` in the memory, without a name.
fn store_channel(memory: &mut Configuration, address: MemoryChannelAddress) -> ChangeResult<()> {
    let (_address, record) = parse_memory_channel(RECORD)?;
    let mut channels = Channels::read(memory)?;
    channels.set(address, &record)?;
    channels.store(memory)?;
    Ok(())
}

/// Store `changes` in the memory without any check.
fn store_settings(memory: &mut Configuration, changes: &[Change]) -> ChangeResult<()> {
    *memory = stored(memory, changes).map_err(|error| error.to_string())?;
    Ok(())
}

/// Empty every channel of `radio` as firmware 1.02 does: no band, no lockout.
fn empty_channels(radio: &UsbRadio<Computer>) {
    let mut machine = radio.host().machine();
    let flags = machine.memory.iter_mut().skip(0x2000).take(4 * 1138);
    for (place, byte) in flags.enumerate() {
        *byte = if matches!(place % 4, 0 | 3) { 0xFF } else { 0 };
    }
}

/// A radio that holds `changes` besides what it leaves the factory with.
fn with(changes: &[Change]) -> Result<UsbRadio<Computer>, Box<dyn std::error::Error>> {
    let settings = Settings::new(stored(factory()?.configuration(), changes)?)?;
    Ok(found(Computer::with(&settings))?)
}

/// Zero the access-point pages of `radio` as firmware 1.02 does.
fn empty_access_points(radio: &UsbRadio<Computer>) {
    let mut machine = radio.host().machine();
    let start = ACCESS_POINT_LIST.start() as usize;
    let len = ACCESS_POINT_LIST.len() as usize;
    for byte in machine.memory.iter_mut().skip(start).take(len) {
        *byte = 0;
    }
}

/// The part with the Wi-Fi networks.
const NETWORKS: &[MemoryPart] = &[MemoryPart::AccessPoints];

/// The Wi-Fi networks that `radio` holds.
async fn networks_of(
    radio: &mut UsbRadio<Computer>,
) -> Result<AccessPointList, Box<dyn std::error::Error>> {
    let memory = radio.read_memory(&AccessPointList::regions()).await?;
    Ok(AccessPointList::read(&memory)?)
}

/// Fill what `radio` holds of `part` with a value for each address.
fn fill_part(radio: &UsbRadio<Computer>, part: MemoryPart, step: u32) -> TestResult {
    let mut machine = radio.host().machine();
    for region in part.regions() {
        for address in region.start()..region.end() {
            *machine
                .memory
                .get_mut(usize::try_from(address)?)
                .ok_or("a byte of the memory")? = u8::try_from((address + step) % 251)?;
        }
    }
    drop(machine);
    Ok(())
}

#[tokio::test]
async fn a_backup_holds_and_names_the_parts_that_were_asked_for() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let pages = |parts: &[MemoryPart]| -> usize {
        let parts = parts.iter().map(|part| part.pages().len());
        EVERYTHING + parts.sum::<usize>()
    };
    let picture = MemoryPart::StartupPicture(Profile::Pm2);
    for (name, parts, layout) in [
        ("standard.d750", vec![], D750Layout::Radio),
        (
            "lists.d750",
            vec![
                MemoryPart::AccessPoints,
                MemoryPart::PairedDevices,
                MemoryPart::PositionMemory,
                MemoryPart::ReceivedLists,
            ],
            D750Layout::Radio,
        ),
        ("picture.d750", vec![picture], D750Layout::Program),
    ] {
        let steps_seen = watch(&mut radio);
        let saved = radio.back_up_with(folder.file(name), &parts).await?;
        assert_eq!(taken(&steps_seen), steps(pages(&parts), true, 0), "{name}");
        assert_eq!(saved.parts(), parts, "{name}");
        let file = D750File::from_bytes(&std::fs::read(folder.file(name))?)?;
        assert_eq!(file.layout(), layout, "{name}");
        assert_eq!(
            file.header().parts(),
            (!parts.is_empty()).then(|| parts.clone()),
            "{name}"
        );
        let read = Configuration::from_d750(&file)?;
        assert_eq!(read.parts(), parts, "{name}: every byte of them is 0xFF");
        assert!(read.pages().eq(saved.pages()), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn every_part_but_the_received_lists_is_put_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let parts = [
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::StartupPicture(Profile::PmOff),
    ];
    for part in parts {
        fill_part(&radio, part, 0)?;
    }
    fill_part(&radio, MemoryPart::ReceivedLists, 0)?;
    let _saved = radio
        .back_up_with(folder.file("whole.d750"), &MemoryPart::ALL)
        .await?;
    let original = memory(&radio);
    for part in parts {
        fill_part(&radio, part, 1)?;
    }
    let changed = memory(&radio);

    let refused = failed(
        radio
            .restore_with(
                folder.file("a.d750"),
                folder.file("whole.d750"),
                &MemoryPart::ALL,
            )
            .await,
    )?;
    assert_eq!(
        refused.to_string(),
        "the received stations, messages and calls can be saved, but not restored; \
         nothing was changed"
    );

    let report = radio
        .restore(folder.file("b.d750"), folder.file("whole.d750"))
        .await?;
    assert!(!report.memory_changed(), "no part is asked for: {report}");
    let report = radio
        .restore_with(folder.file("c.d750"), folder.file("whole.d750"), &parts)
        .await?;
    assert!(report.memory_changed(), "{report}");
    assert!(memory(&radio) == original, "every byte is back");

    let report = radio
        .restore_with(folder.file("d.d750"), folder.file("c.d750"), &parts)
        .await?;
    assert!(report.memory_changed(), "{report}");
    assert!(memory(&radio) == changed, "the new backup holds the parts");
    Ok(())
}

#[tokio::test]
async fn a_setting_and_an_access_point_change_together_and_the_backup_takes_them_back() -> TestResult
{
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let original = memory(&radio);
    let steps_seen = watch(&mut radio);
    let louder = Setting::BeepVolume.to("Level 7")?;
    let network = AccessPoint::new("Home", AccessPointSecurity::Wpa2Psk, "secret")?;
    let stored_network = network.clone();
    let report = radio
        .change_memory_with(&backup, NETWORKS, move |memory| {
            memory.change_settings([louder])?;
            let mut networks = AccessPointList::read(memory)?;
            let slot = networks.upsert(stored_network)?;
            networks.store(memory)?;
            Ok(slot)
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
        "a line for the setting and one for the memory"
    );
    assert_eq!(report.changed().len(), 1, "one setting: {report}");
    assert!(report.memory_changed(), "a network was stored");
    assert_eq!(report.value(), &0, "the network went into slot 0");
    assert_eq!(
        taken(&steps_seen),
        steps(EVERYTHING + 4, true, 2),
        "the setting and the access point page"
    );

    let saved = D750File::from_bytes(&std::fs::read(&backup)?)?;
    let saved_settings = Settings::new(Configuration::from_d750(&saved)?)?;
    assert_eq!(
        saved_settings.differences(&factory()?),
        [],
        "the old settings"
    );
    let start = ACCESS_POINT_LIST.start() as usize;
    let end = ACCESS_POINT_LIST.end() as usize;
    let saved_network = saved
        .image_bytes()
        .get(start..end)
        .ok_or("the backup holds the access point list")?;
    let original_network: Vec<u8> = original
        .iter()
        .skip(start)
        .take(end - start)
        .copied()
        .collect();
    assert_eq!(
        saved_network,
        original_network.as_slice(),
        "the old access points"
    );

    let settings = radio.read_settings().await?;
    assert_eq!(
        settings.get(Setting::BeepVolume),
        "Level 7",
        "it was stored"
    );
    let networks = networks_of(&mut radio).await?;
    assert_eq!(networks.get(0), Some(&network), "the network was stored");
    assert_eq!(radio.host().machine().writes(), 2, "one write a page");
    Ok(())
}

#[tokio::test]
async fn a_backup_with_access_points_takes_them_back() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let old = AccessPoint::new("Home", AccessPointSecurity::Wpa2Psk, "secret")?;
    let old_stored = old.clone();
    let _report = radio
        .change_memory_with(folder.file("old.d750"), NETWORKS, move |memory| {
            let mut networks = AccessPointList::read(memory)?;
            let _slot = networks.upsert(old_stored)?;
            networks.store(memory)?;
            Ok(())
        })
        .await?;
    let original = memory(&radio);

    let new = AccessPoint::new("Cafe", AccessPointSecurity::Open, "")?;
    let new_stored = new.clone();
    let _report = radio
        .change_memory_with(&backup, NETWORKS, move |memory| {
            let mut networks = AccessPointList::read(memory)?;
            networks.set(0, new_stored)?;
            networks.store(memory)?;
            Ok(())
        })
        .await?;
    let networks = networks_of(&mut radio).await?;
    assert_eq!(networks.get(0), Some(&new), "the other network is stored");

    let steps_seen = watch(&mut radio);
    let report = radio
        .restore_with(folder.file("between.d750"), &backup, NETWORKS)
        .await?;
    assert!(
        report.memory_changed(),
        "the network was restored: {report}"
    );
    assert_eq!(
        taken(&steps_seen),
        steps(EVERYTHING + 4, true, 1),
        "the access point list was read and its page was written"
    );
    let networks = networks_of(&mut radio).await?;
    assert_eq!(networks.get(0), Some(&old), "the old network is back");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn standard_exports_leave_stored_networks_alone() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let network = AccessPoint::new("Cafe", AccessPointSecurity::Open, "")?;
    let _report = radio
        .change_memory_with(folder.file("original.d750"), NETWORKS, move |memory| {
            let mut networks = AccessPointList::read(memory)?;
            networks.set(0, network)?;
            networks.store(memory)?;
            Ok(())
        })
        .await?;
    let original = memory(&radio);
    let standard = radio.back_up(folder.file("standard.d750")).await?;
    let path = folder.file("export.d750");
    for layout in [D750Layout::Program, D750Layout::Radio] {
        for fill in [UnreadFill::Zero, UnreadFill::Erased] {
            let file = D750File::from_configuration(&standard, layout, fill)?;
            std::fs::write(&path, file.to_bytes())?;
            let steps_seen = watch(&mut radio);
            let report = radio.restore(folder.file("before.d750"), &path).await?;
            assert!(!report.memory_changed(), "{layout:?} {fill:?}");
            assert_eq!(taken(&steps_seen), steps(EVERYTHING, false, 0));
            let unused = folder.file("unused.d750");
            let error = failed(radio.restore_with(unused, &path, NETWORKS).await)?;
            assert_eq!(
                error.to_string(),
                format!(
                    "{} cannot be restored: the saved configuration does not hold \
                     the Wi-Fi networks; nothing was changed",
                    path.display()
                ),
                "{layout:?} {fill:?}"
            );
            assert!(memory(&radio) == original, "the network survived");
        }
    }
    Ok(())
}

#[tokio::test]
async fn missing_or_invalid_parts_fail_before_open() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let path = folder.file("standard.d750");
    let backup = folder.file("before.d750");
    let _standard = radio.back_up(&path).await?;
    let opens = radio.host().machine().opens;
    for part in MemoryPart::ALL
        .into_iter()
        .filter(|part| part.is_restorable())
    {
        let missing = failed(radio.restore_with(&backup, &path, &[part]).await)?;
        let Failure::Contents { source, .. } = missing.failure() else {
            return Err(missing.into());
        };
        assert_eq!(
            source.downcast_ref(),
            Some(&RestoreError::NotHeld { part }),
            "{missing}"
        );
    }

    let (header, mut image) = D750File::from_bytes(&std::fs::read(&path)?)?.into_parts();
    *image
        .get_mut(ACCESS_POINT_LIST.start() as usize)
        .ok_or("missing list")? = 1;
    std::fs::write(&path, D750File::new(header, image)?.to_bytes())?;
    let invalid = failed(radio.restore_with(&backup, &path, NETWORKS).await)?;
    assert!(
        !invalid.to_string().contains("FF, FF"),
        "no SSID bytes in the message"
    );
    assert!(
        !format!("{invalid:?}").contains("FF, FF"),
        "no SSID bytes in debug output"
    );
    let Failure::Contents { source, .. } = invalid.failure() else {
        return Err(invalid.into());
    };
    assert!(
        matches!(
            source.downcast_ref(),
            Some(AccessPointError::Entry { slot: 0, .. })
        ),
        "{invalid}"
    );
    assert_eq!(radio.host().machine().opens, opens);
    assert!(!backup.exists(), "no backup was needed");
    Ok(())
}

#[tokio::test]
async fn a_backup_with_an_empty_access_point_list_clears_the_networks() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("empty.d750");
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let original = memory(&radio);
    let louder = Setting::BeepVolume.to("Level 7")?;
    let _report = radio
        .change_memory_with(&backup, NETWORKS, move |memory| {
            memory.change_settings([louder])?;
            Ok(())
        })
        .await?;

    let new = AccessPoint::new("Cafe", AccessPointSecurity::Open, "")?;
    let new_stored = new.clone();
    let _report = radio
        .change_memory_with(folder.file("added.d750"), NETWORKS, move |memory| {
            let mut networks = AccessPointList::read(memory)?;
            let _slot = networks.upsert(new_stored)?;
            networks.store(memory)?;
            Ok(())
        })
        .await?;
    let networks = networks_of(&mut radio).await?;
    assert_eq!(networks.get(0), Some(&new), "the network is stored");

    let steps_seen = watch(&mut radio);
    let report = radio
        .restore_with(folder.file("between.d750"), &backup, NETWORKS)
        .await?;
    assert!(
        report.memory_changed(),
        "the empty list was restored: {report}"
    );
    assert_eq!(
        taken(&steps_seen),
        steps(EVERYTHING + 4, true, 2),
        "the setting and the access point page were written"
    );
    let networks = networks_of(&mut radio).await?;
    assert!(networks.is_empty(), "the list is empty");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn a_change_with_access_points_that_changes_nothing_writes_nothing() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let steps_seen = watch(&mut radio);
    let report = radio
        .change_memory_with(folder.file("before.d750"), NETWORKS, |memory| {
            let networks = AccessPointList::read(memory)?;
            networks.store(memory)?;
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
        steps(EVERYTHING + 4, false, 0),
        "the radio was only read"
    );
    assert_eq!(radio.host().machine().writes(), 0, "nothing was written");
    assert_eq!(folder.files()?, 0, "there is no file");
    Ok(())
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
            channels.set_name(address, &ChannelNameText::new("Simplex")?);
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
    error: &'a UsbRadioError,
    radio: &UsbRadio<Computer>,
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
    let source: &AccessPointError = refused_by_function(&error, &radio, &folder)?;
    assert!(
        matches!(source, AccessPointError::NotRead(_)),
        "what the list said: {source}"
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
