//! The parts of the memory that a standard backup leaves out.

use super::*;
use crate::memory::{
    AccessPoint, AccessPointError, AccessPointSecurity, MemoryPart, restore::RestoreError,
};
use crate::protocol::mcp::regions::{self, ACCESS_POINT_LIST};

/// Zero the access-point pages of `radio` as firmware 1.02 does.
fn empty_access_points(radio: &TmD750<Computer>) {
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
    radio: &mut TmD750<Computer>,
) -> Result<AccessPointList, Box<dyn std::error::Error>> {
    let memory = radio.read_memory(&AccessPointList::regions()).await?;
    Ok(AccessPointList::read(&memory)?)
}

/// Fill what `radio` holds of `part` with a value for each address.
fn fill_part(radio: &TmD750<Computer>, part: MemoryPart, step: u32) -> TestResult {
    for region in part.regions() {
        fill_region(radio, region, step)?;
    }
    Ok(())
}

/// Fill what `radio` holds in `region` with a value for each address.
fn fill_region(radio: &TmD750<Computer>, region: Region, step: u32) -> TestResult {
    let mut machine = radio.host().machine();
    for address in region.start()..region.end() {
        *machine
            .memory
            .get_mut(usize::try_from(address)?)
            .ok_or("a byte of the memory")? = u8::try_from((address + step) % 251)?;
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
async fn a_backup_for_the_card_has_all_that_an_import_takes() -> TestResult {
    let folder = Folder::new()?;
    let path = folder.file("for the card.d750");
    let mut radio = fresh()?;
    let standard = radio.read_memory(&regions::menu_regions()).await?;
    let others = standard.missing_for_import();
    assert_ne!(others, [], "a standard backup lacks something");
    for region in &others {
        fill_region(&radio, *region, 0)?;
    }

    let saved = radio.back_up_for_card(&path).await?;
    assert_eq!(saved.missing_for_import(), []);
    assert!(saved.is_standard());
    let file = D750File::from_bytes(&std::fs::read(&path)?)?;
    assert_eq!(file.layout(), D750Layout::Radio);
    let held = memory(&radio);
    for region in [regions::menu_regions(), regions::card_import()].concat() {
        let bytes = region.start() as usize..region.end() as usize;
        assert!(
            file.image_bytes().get(bytes.clone()) == held.get(bytes),
            "{region:?} is as in the radio"
        );
    }
    let parts = [
        MemoryPart::AccessPoints,
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
    ];
    assert_eq!(file.header().parts().as_deref(), Some(parts.as_slice()));

    let report = radio.restore(folder.file("none.d750"), &path).await?;
    assert!(!report.memory_changed(), "it is a backup as well: {report}");
    let opens = opens_and_closes(&radio);
    let again = failed(radio.back_up_for_card(&path).await)?;
    assert!(matches!(again.failure(), Failure::Backup(_)), "{again}");
    assert_eq!(opens_and_closes(&radio), opens, "the file is there already");
    Ok(())
}

#[tokio::test]
async fn a_part_is_put_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let parts = [
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::ReceivedLists,
        MemoryPart::StartupPicture(Profile::PmOff),
    ];
    for part in parts {
        fill_part(&radio, part, 0)?;
    }
    let _saved = radio
        .back_up_with(folder.file("whole.d750"), &MemoryPart::ALL)
        .await?;
    let original = memory(&radio);
    // Like the bytes above, these make no message that is being sent.
    for part in parts {
        fill_part(&radio, part, 2)?;
    }
    let changed = memory(&radio);

    let report = radio
        .restore(folder.file("a.d750"), folder.file("whole.d750"))
        .await?;
    assert!(!report.memory_changed(), "no part is asked for: {report}");
    let report = radio
        .restore_with(folder.file("b.d750"), folder.file("whole.d750"), &parts)
        .await?;
    assert!(report.memory_changed(), "{report}");
    assert!(memory(&radio) == original, "every byte is back");

    let report = radio
        .restore_with(folder.file("c.d750"), folder.file("b.d750"), &parts)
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
    let network = AccessPoint::new("Home", AccessPointSecurity::Wpa2Psk, "a password")?;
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
    let old = AccessPoint::new("Home", AccessPointSecurity::Wpa2Psk, "a password")?;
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
    for part in MemoryPart::ALL {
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

/// Put a WPA2 password of 64 characters that is no key into slot 2, past the
/// checks of [`AccessPoint`].
fn store_commands(memory: &mut Configuration) -> ChangeResult<()> {
    let text = "a b;".repeat(16);
    let mut networks = AccessPointList::read(memory)?;
    networks.set(
        2,
        AccessPoint::new("Home", AccessPointSecurity::Sae, &text)?,
    )?;
    networks.store(memory)?;
    let security = ACCESS_POINT_LIST.start() + 2 * 128 + 32;
    memory
        .bytes_mut(Region::new(security, security + 1)?)?
        .fill(0);
    Ok(())
}

#[tokio::test]
async fn a_password_that_may_be_a_command_is_not_stored() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    empty_access_points(&radio);
    let changed = radio
        .change_memory_with(&backup, NETWORKS, store_commands)
        .await;
    let error = failed(changed)?;
    let source: &AccessPointError = refused_by_function(&error, &radio, &folder)?;
    let message = "access point slot 2: a WPA2 network has a password of 8 to 63 characters \
                   or a key of 64 hexadecimal digits";
    assert_eq!(source.to_string(), message);

    let path = folder.file("foreign.d750");
    let mut foreign = radio
        .back_up_with(folder.file("own.d750"), NETWORKS)
        .await?;
    store_commands(&mut foreign).map_err(|error| error.to_string())?;
    let file = D750File::from_configuration(&foreign, D750Layout::Radio, UnreadFill::Erased)?;
    std::fs::write(&path, file.to_bytes())?;
    let original = memory(&radio);
    let error = failed(radio.restore_with(&backup, &path, NETWORKS).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "{} cannot be restored: {message}; nothing was changed",
            path.display()
        )
    );
    let _report = radio.restore(&backup, &path).await?;
    assert!(memory(&radio) == original, "nor without the networks");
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
