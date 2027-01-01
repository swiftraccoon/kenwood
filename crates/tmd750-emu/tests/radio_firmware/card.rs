//! The memory card in the slot of the operation panel: what the radio takes
//! from the files of the library, and what the library reads from its own.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::file::{D750File, D750Header, D750Layout, UnreadFill};
use kenwood_tmd750::memory::AccessPointList;
use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
use kenwood_tmd750::memory::mic_e::MicETypeCodeTables;
use kenwood_tmd750::memory::position::PositionMemory;
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, PositionAccuracy, RegionIndex, RepeaterList, RepeaterListKind,
    RepeaterMode, RepeaterModels, RepeaterNames, RepeaterPosition, RepeaterRecord, UtcOffset,
    VoiceCode,
};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::protocol::mcp::regions::{self, card_import};
use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::types::{
    Band, Coordinate, DstarCallsign, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere,
    MemoryChannelAddress, Region, SquelchLevel,
};
use kenwood_tmd750::{Channels, Configuration, MemoryPart, Profile, Setting, StartupPicture};
use tmd750_emu::radio::{EmulatedRadio, Key, MemoryCard, Port};
use tokio::time::Instant;

use super::support::{
    Failure, Findings, TestResult, change_settings, connect, differences, find_radio,
    switch_off_and_on, switch_on,
};
use crate::checks::one_call::{LAST_MENU_ITEM, SQUELCH_LEVELS, regions_with};
use crate::checks::records::plain;
use crate::checks::{lists, tasks};

/// The folders of the card in which the radio looks for its files.
const SETTINGS: &str = "KENWOOD/TM-D750/SETTINGS/DATA";
const REPEATERS: &str = "KENWOOD/TM-D750/SETTINGS/RPT_LIST";
const CALLSIGNS: &str = "KENWOOD/TM-D750/SETTINGS/CALLSIGN_LIST";
const HOTSPOTS: &str = "KENWOOD/TM-D750/SETTINGS/HOTSPOT_LIST";

/// The keys for a task in the menu: the number of its item, then `[ENC]` for
/// what is marked. To import, that is the last file of the folder.
const IMPORT_SETTINGS: &[Key] = &[Key::Digit8, Key::Digit1, Key::Digit0, Key::Dial];
/// To export, that is a new file, and then its name.
const EXPORT_SETTINGS: &[Key] = &[Key::Digit8, Key::Digit0, Key::Digit0, Key::Dial, Key::Dial];

/// Most time for an import or an export. With all settings, an import takes up
/// to 30 seconds and an export up to 47.
const MENU_TIME: Duration = Duration::from_secs(90);

/// Menu 810 as the [`LAST_MENU_ITEM`].
const PLACE_OF_MENU_810: [u8; 2] = [184, 0];

/// All that the lists of [`lists::fill`] need besides a standard backup.
const LISTS: [MemoryPart; 4] = [
    MemoryPart::AccessPoints,
    MemoryPart::PairedDevices,
    MemoryPart::PositionMemory,
    MemoryPart::ReceivedLists,
];

/// Press a key, and wait until the radio takes the next one.
pub(crate) async fn press(emulated: &EmulatedRadio, key: Key) -> TestResult {
    emulated.hold_key(key, Duration::from_millis(50)).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

/// Open the menu, and press these keys there.
pub(crate) async fn open(emulated: &EmulatedRadio, keys: &[Key]) -> TestResult {
    press(emulated, Key::Menu).await?;
    for key in keys {
        press(emulated, *key).await?;
    }
    Ok(())
}

/// Put a card with this file into the slot of the panel, or one without files,
/// and wait until the radio can use it. The radio has to have `Operation Panel`
/// as its setting `SD Card Slot`.
async fn insert(emulated: &EmulatedRadio, file: Option<(&str, &[u8])>) -> TestResult {
    let mut card = MemoryCard::new();
    if let Some((path, bytes)) = file {
        card.write(path, bytes)?;
    }
    emulated.insert_card(card)?;
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let ready = async {
        while !radio.get_memory_card_ready().await? {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, Failure>(())
    };
    let ready = tokio::time::timeout(Duration::from_secs(10), ready).await;
    ready.map_err(|_late| "the radio does not say that the card is ready")??;
    Ok(())
}

/// Import with these keys, answer with `[OK]`, and wait until the radio starts
/// again.
async fn import(emulated: &EmulatedRadio, keys: &[Key]) -> TestResult {
    let starts = emulated.starts()?;
    open(emulated, keys).await?;
    let restarted = async {
        while emulated.starts()? == starts {
            press(emulated, Key::Ok).await?;
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        Ok::<_, Failure>(())
    };
    let restarted = tokio::time::timeout(MENU_TIME, restarted).await;
    restarted.map_err(|_late| "the radio did not start again after the import")??;
    Ok(())
}

/// Try to import with these keys, and answer with `[OK]` for as long as an
/// import would take. The radio does not start again.
async fn try_to_import(emulated: &EmulatedRadio, keys: &[Key], time: Duration) -> TestResult {
    let starts = emulated.starts()?;
    open(emulated, keys).await?;
    let end = Instant::now() + time;
    while Instant::now() < end {
        press(emulated, Key::Ok).await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    assert_eq!(emulated.starts()?, starts, "the radio started again");
    Ok(())
}

/// Export with these keys, and give the path and the bytes of the file that the
/// radio has written.
async fn export(emulated: &EmulatedRadio, keys: &[Key]) -> Result<(String, Vec<u8>), Failure> {
    let before = emulated.card()?.ok_or("there is no card")?;
    open(emulated, keys).await?;
    let written = async {
        let (mut last, mut quiet) = (None, 0);
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let card = emulated.card()?.ok_or("there is no card")?;
            let new = card.files().find(|(path, _)| before.read(path).is_none());
            let new = new.map(|(path, bytes)| (path.to_owned(), bytes.to_vec()));
            quiet = if new.is_some() && new == last {
                quiet + 1
            } else {
                0
            };
            // The radio never rests that long before it has written everything.
            if quiet == 4 {
                return Ok::<_, Failure>(new);
            }
            last = new;
        }
    };
    let written = tokio::time::timeout(MENU_TIME, written).await;
    let written = written.map_err(|_late| "the radio did not write a file")??;
    written.ok_or_else(|| "the radio did not write a file".into())
}

/// What a file has in the pages that `like` holds, as far as it reaches.
fn in_file(file: &D750File, like: &Configuration) -> Result<Configuration, Failure> {
    let image = file.image_bytes();
    let pages = like.pages().filter_map(|(page, _)| {
        let region = page.region();
        let bytes = image.get(region.start() as usize..region.end() as usize)?;
        Some((page, bytes.to_vec()))
    });
    Ok(Configuration::from_pages(like.identity().clone(), pages)?)
}

/// The addresses in `regions` at which two memories differ. Of each region it
/// gives the first 16.
fn differing(
    before: &Configuration,
    after: &Configuration,
    regions: &[Region],
) -> Result<Vec<u32>, Failure> {
    let mut addresses = Vec::new();
    for region in regions {
        let pairs = before.bytes(*region)?.iter().zip(after.bytes(*region)?);
        let differ = (region.start()..).zip(pairs);
        let differ = differ.filter(|(_, (before, after))| before != after);
        addresses.extend(differ.map(|(address, _)| address).take(16));
    }
    Ok(addresses)
}

/// Only the slot of the panel has a card, and then none has one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn each_slot_has_its_own_answer() -> TestResult {
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    emulated.insert_card(MemoryCard::new())?;
    for expected in [[false, true], [false, false]] {
        let files = tempfile::tempdir()?;
        let mut radio = find_radio(&emulated).await?;
        let usable = tasks::usable_cards(&mut radio, files.path(), &mut findings).await?;
        findings.holds(usable == expected, format!("{usable:?}, not {expected:?}"));
        let _card = emulated.take_card()?;
    }
    findings.conclude()
}

/// The addresses at which the memory of a radio has changed, but for the
/// [`LAST_MENU_ITEM`].
fn changed(before: &Configuration, after: &Configuration) -> Result<Vec<u32>, Failure> {
    let mut addresses = differing(before, after, &everything())?;
    let last_item = LAST_MENU_ITEM.start()..LAST_MENU_ITEM.end();
    addresses.retain(|address| !last_item.contains(address));
    Ok(addresses)
}

/// The parts of `regions` that `memory` holds.
fn held_of(memory: &Configuration, regions: &[Region]) -> Vec<Region> {
    let mut held = Vec::new();
    for region in regions {
        for part in memory.regions() {
            let start = region.start().max(part.start());
            held.extend(Region::new(start, region.end().min(part.end())));
        }
    }
    held
}

/// All that a backup reads, and all that an import takes.
fn everything() -> Vec<Region> {
    let mut regions = regions_with(&LISTS);
    regions.extend(card_import());
    regions
}

/// What an import neither takes from the file nor empties, but for the start-up
/// pictures and what the radio refuses to give.
fn left_alone() -> Vec<Region> {
    let mut others = card_import();
    others.extend(regions::RX_HISTORY);
    others.extend([regions::TX_HISTORY, regions::LINK_HISTORY]);
    others.extend(regions::REFUSED);
    others.push(regions::STARTUP_BITMAP);
    others.sort_unstable_by_key(|region| region.start());
    let mut left = Vec::new();
    let mut next = 0;
    for region in others {
        left.extend(Region::new(next, region.start()));
        next = region.end();
    }
    left
}

/// A radio with something in every list, which uses the slot of the panel and
/// has these other changes. Gives what they made of its memory, too.
async fn filled_radio(
    change: impl FnOnce(&mut Configuration) -> TestResult + Send + 'static,
) -> Result<(EmulatedRadio, Configuration), Failure> {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let filled = radio
        .change_memory_with(files.path().join("new.d750"), &LISTS, |memory| {
            lists::fill(memory)?;
            memory.change_settings([Setting::SdCardSlot.to("Operation Panel")?])?;
            change(memory)?;
            Ok(memory.clone())
        })
        .await?;
    Ok((emulated, filled.into_value()))
}

/// Put the lists of D-STAR calls of one memory into another.
fn copy_calls(from: &Configuration, to: &mut Configuration) -> TestResult {
    RxHistory::read(from)?.store(to)?;
    TxHistory::read(from)?.store(to)?;
    LinkHistory::read(from)?.store(to)?;
    Ok(())
}

/// A new radio takes a file of `TmD750::back_up_for_card` as a whole, with the
/// profile in use and the beacons. The start-up pictures and the APRS lists
/// stay. The lists of D-STAR calls are empty. `TmD750::change_memory_with` can
/// put back those of an earlier backup. A restore of that backup does so, too,
/// but it also undoes the import.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_radio_takes_a_whole_backup() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let mut findings = Findings::default();
    let (source, filled) = filled_radio(|memory| {
        memory.change_settings([
            Setting::ActiveProfile.to("PM1")?,
            Setting::AprsBeaconMethod.to("PTT")?,
            Setting::PowerOnMessage.to("SOURCE")?,
        ])?;
        Ok(())
    })
    .await?;
    source.turn_squelch_knob(Band::A, SquelchLevel::new(9)?)?;
    let mut radio = find_radio(&source).await?;
    let saved = radio.back_up_for_card(file("whole.d750")).await?;
    let missing = saved.missing_for_import();
    findings.holds(missing.is_empty(), format!("the backup lacks {missing:?}"));
    drop((radio, source));
    let bytes = std::fs::read(file("whole.d750"))?;

    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let points = StartupPicture::WIDTH * StartupPicture::HEIGHT;
    let picture = StartupPicture::from_rgb(&vec![0x5A; points as usize * 3])?;
    let _report = radio
        .change_startup_picture_in(Profile::Pm2, file("picture.d750"), &picture)
        .await?;
    // The APRS lists of the source, but with other callsigns.
    let received = filled.clone();
    let _changed = radio
        .change_memory_with(file("own.d750"), &LISTS, move |memory| {
            AprsStations::read(&received)?.store(memory)?;
            AprsMessages::read(&received)?.store(memory)?;
            lists::put(memory, 0x1_5100, b"N0CALL\0")?;
            lists::put(memory, 0x1_C001, b"N0CALL\0")?;
            lists::put(memory, 0x2_0000, &lists::received_call(*b"N0CALL  ", 5))?;
            lists::put(memory, 0x1_FB00, &lists::sent_call(*b"N0CALL  ", 6))?;
            memory.change_settings([Setting::SdCardSlot.to("Operation Panel")?])?;
            Ok(())
        })
        .await?;
    let held = radio.back_up_with(file("held.d750"), &LISTS).await?;
    drop(radio);
    insert(
        &emulated,
        Some((&format!("{SETTINGS}/BACKUP.d750"), &bytes)),
    )
    .await?;
    import(&emulated, IMPORT_SETTINGS).await?;

    let mut radio = find_radio(&emulated).await?;
    let found = radio.read_memory(&everything()).await?;
    let whole = in_file(&D750File::from_bytes(&bytes)?, &found)?;
    let others = differing(&whole, &found, &card_import())?;
    // At each start the radio takes the squelch levels from its knobs. It changes
    // no other byte by itself.
    let squelch = SQUELCH_LEVELS[0] + Profile::Pm1.offset();
    findings.holds(
        others == [squelch],
        format!("not as in the file at {others:x?}"),
    );
    let saved = Settings::new(saved)?;
    let others = saved.differences(&Settings::new(found.clone())?);
    findings.holds(others.is_empty(), format!("other settings: {others:?}"));
    let mut expected = filled;
    AprsStations::read(&held)?.store(&mut expected)?;
    AprsMessages::read(&held)?.store(&mut expected)?;
    RxHistory::default().store(&mut expected)?;
    TxHistory::default().store(&mut expected)?;
    LinkHistory::default().store(&mut expected)?;
    lists::compare(&expected, &found, "after the import", &mut findings)?;
    let own = radio.read_startup_picture_in(Profile::Pm2).await?;
    findings.holds(own == picture, "another start-up picture");

    let calls = held.clone();
    let _changed = radio
        .change_memory_with(
            file("imported.d750"),
            &[MemoryPart::ReceivedLists],
            move |memory| copy_calls(&calls, memory),
        )
        .await?;
    let found = radio.read_memory(&everything()).await?;
    copy_calls(&held, &mut expected)?;
    lists::compare(&expected, &found, "with the calls", &mut findings)?;
    let others = saved.differences(&Settings::new(found)?);
    findings.holds(others.is_empty(), format!("the calls changed {others:?}"));

    let _report = radio
        .restore_with(file("changed.d750"), file("held.d750"), &LISTS)
        .await?;
    let found = radio.read_memory(&everything()).await?;
    lists::compare(&held, &found, "after the restore", &mut findings)?;
    let others = Settings::new(held)?.differences(&Settings::new(found)?);
    let is_kept = others
        .iter()
        .all(|other| other.setting().is_kept_by_restore());
    findings.holds(is_kept, format!("not restored: {others:?}"));
    findings.conclude()
}

/// An import takes the bytes that a standard backup lacks from the fill of its
/// file. So the stored positions and the Wi-Fi networks are gone. All that the
/// backup has stays, in every profile, and so does what no import takes.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_standard_backup_costs_what_it_lacks() -> TestResult {
    let mut findings = Findings::default();
    let all = [everything(), left_alone()].concat();
    for fill in [UnreadFill::Erased, UnreadFill::Zero] {
        let files = tempfile::tempdir()?;
        let (emulated, _filled) = filled_radio(|memory| {
            memory.change_settings([
                Setting::PowerOnMessage.to("PM OFF")?,
                Setting::PowerOnMessage.to("ONE")?.in_profile(Profile::Pm1),
                Setting::PowerOnMessage.to("FIVE")?.in_profile(Profile::Pm5),
            ])?;
            Ok(())
        })
        .await?;
        let mut radio = find_radio(&emulated).await?;
        let standard = radio.back_up(files.path().join("standard.d750")).await?;
        let whole = radio.read_memory(&all).await?;
        drop(radio);
        let positions = PositionMemory::read(&whole)?.len();
        let network = AccessPointList::read(&whole)?.find_ssid("Example");
        findings.holds(positions == 2 && network.is_some(), "the radio has them");

        let made = D750File::from_configuration(&standard, D750Layout::Radio, fill)?;
        let path = format!("{SETTINGS}/BACKUP.d750");
        insert(&emulated, Some((&path, &made.to_bytes()))).await?;
        import(&emulated, IMPORT_SETTINGS).await?;
        let mut radio = find_radio(&emulated).await?;
        let found = radio.read_memory(&all).await?;
        let kept = [held_of(&standard, &card_import()), left_alone()].concat();
        let others = differing(&whole, &found, &kept)?;
        findings.holds(
            others.is_empty(),
            format!("{fill:?}: changed at {others:x?}"),
        );
        let positions = PositionMemory::read(&found)?;
        findings.holds(positions.is_empty(), format!("{fill:?}: a position"));
        let networks = AccessPointList::read(&found)?;
        findings.holds(networks.is_empty(), format!("{fill:?}: a network"));
    }
    findings.conclude()
}

/// The radio refuses a file with another second part of the radio type, or with
/// another byte 32 than zero: nothing changes, and it does not start again. The
/// first part of the type is not compared, so a file for `E,2,1` is taken.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_file_with_another_header_is_refused() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::SdCardSlot.to("Operation Panel")?]).await?;
    let mut radio = find_radio(&emulated).await?;
    let whole = files.path().join("whole.d750");
    let saved = radio.back_up_for_card(&whole).await?;
    let before = radio.read_memory(&everything()).await?;
    drop(radio);
    assert_eq!(saved.identity().radio_type.as_str(), "K,2,1");
    let mut file = D750File::from_bytes(&std::fs::read(whole)?)?;
    let message = Setting::PowerOnMessage.to("OTHER")?;
    let mut memory = Configuration::from_d750(&file)?;
    memory.change_settings([message.clone()])?;
    memory.store(&mut file)?;
    let path = format!("{SETTINGS}/BACKUP.d750");
    for (offset, bytes, is_taken) in [
        (128, b"K11".as_slice(), false),
        (32, &[1], false),
        (128, b"E21", true),
    ] {
        let mut other = file.to_bytes();
        let place = other.get_mut(offset..offset + bytes.len());
        place.ok_or("the header")?.copy_from_slice(bytes);
        insert(&emulated, Some((&path, &other))).await?;
        if is_taken {
            import(&emulated, IMPORT_SETTINGS).await?;
        } else {
            try_to_import(&emulated, IMPORT_SETTINGS, Duration::from_secs(45)).await?;
        }
        // The session also leaves the menu.
        let mut radio = find_radio(&emulated).await?;
        let found = radio.read_memory(&everything()).await?;
        let what = format!("byte {offset}");
        if is_taken {
            let taken = Settings::new(found)?.get(Setting::PowerOnMessage);
            findings.holds(taken == *message.value(), format!("{what}: not taken"));
        } else {
            let others = changed(&before, &found)?;
            findings.holds(others.is_empty(), format!("{what}: changed at {others:x?}"));
            let place = found.bytes(LAST_MENU_ITEM)?;
            findings.holds(place == PLACE_OF_MENU_810, format!("{what}: at {place:?}"));
        }
    }
    findings.conclude()
}

/// The radio takes the first part of a file that ends too early, and then waits
/// for the rest until it is switched off. At its next start it resets its
/// settings, its channels and most lists. Those of repeaters and hotspots stay
/// as they were, and the Mic-E codes are those of the file.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_file_that_ends_too_early_costs_the_settings() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut findings = Findings::default();
    let channel = MemoryChannelAddress::regular(5)?;
    let (source, taken) = filled_radio(move |memory| {
        lists::set_repeaters(memory, &[146_520_000])?;
        let mut channels = Channels::read(memory)?;
        channels.set(channel, plain(146_520_000)?)?;
        channels.store(memory)?;
        Ok(())
    })
    .await?;
    let whole = files.path().join("whole.d750");
    let _saved = find_radio(&source).await?.back_up_for_card(&whole).await?;
    drop(source);
    let mut bytes = std::fs::read(whole)?;
    // Up to the channels and their names, and before the list of repeaters.
    bytes.truncate(D750Header::SIZE + 0x1_5000);

    let own = Setting::PowerOnMessage.to("MINE")?;
    let (emulated, filled) = filled_radio(move |memory| Ok(memory.change_settings([own])?)).await?;
    insert(
        &emulated,
        Some((&format!("{SETTINGS}/BACKUP.d750"), &bytes)),
    )
    .await?;
    try_to_import(&emulated, IMPORT_SETTINGS, Duration::from_secs(45)).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let record = radio
        .get_memory_channel(channel)
        .await?
        .ok_or("channel 5")?;
    let hertz = record.channel.receive_frequency.as_hz();
    findings.holds(hertz == 146_520_000, "the first part is not in the radio");
    drop(radio);

    let emulated = switch_off_and_on(emulated)?;
    // It starts once more after the reset.
    tokio::time::sleep(Duration::from_secs(30)).await;
    let mut radio = find_radio(&emulated).await?;
    let found = radio.read_memory(&everything()).await?;
    let mut radio = find_radio(&switch_on()?).await?;
    let mut expected = radio.read_memory(&everything()).await?;
    let others = Settings::new(expected.clone())?.differences(&Settings::new(found.clone())?);
    findings.holds(others.is_empty(), format!("other settings: {others:?}"));
    for kind in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
        RepeaterList::read(&filled, kind)?.store(&mut expected)?;
    }
    MicETypeCodeTables::read(&taken)?.store(&mut expected)?;
    lists::compare(&expected, &found, "after the reset", &mut findings)?;
    findings.conclude()
}

/// The file of the radio is a backup with every list. Changed by
/// [`Configuration::store`], it changes just that when the radio imports it.
/// The radio also takes a number that is no value of its setting.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_exported_file_can_be_changed_and_imported() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut findings = Findings::default();
    let (emulated, _filled) = filled_radio(|_memory| Ok(())).await?;
    insert(&emulated, None).await?;
    let (path, bytes) = export(&emulated, EXPORT_SETTINGS).await?;
    let is_named =
        path.starts_with(SETTINGS) && Path::new(&path).extension() == Some("d750".as_ref());
    findings.holds(is_named, format!("the file {path}"));
    let mut file = D750File::from_bytes(&bytes)?;
    findings.holds(file.header().layout() == D750Layout::Radio, "the layout");
    let held = Configuration::from_d750(&file)?;
    findings.holds(held.parts() == LISTS, format!("parts: {:?}", held.parts()));
    let mut radio = find_radio(&emulated).await?;
    let all = files.path().join("all.d750");
    let saved = radio.back_up_with(all, &MemoryPart::ALL).await?;
    drop(radio);
    findings.holds(
        held.identity() == saved.identity(),
        "the radio is another one",
    );
    let regions: Vec<Region> = held.regions().collect();
    let others = differing(&held, &saved, &regions)?;
    findings.holds(
        others.is_empty(),
        format!("not as in a backup at {others:x?}"),
    );

    let mut memory = held.clone();
    memory.change_settings([Setting::PowerOnMessage.to("CARD")?])?;
    let mut channels = Channels::read(&memory)?;
    channels.set_name(MemoryChannelAddress::regular(5)?, "Card".parse()?);
    channels.store(&mut memory)?;
    let vox_delay = Region::new(0x5_0517, 0x5_0518)?;
    memory.bytes_mut(vox_delay)?.fill(7);
    let unknown = Settings::new(memory.clone())?.get(Setting::VoxDelay);
    findings.holds(!unknown.is_recognized(), format!("VOX delay {unknown}"));
    let old = file.clone();
    memory.store(&mut file)?;
    let bytes = old.image_bytes().iter().zip(file.image_bytes());
    let changes = bytes.filter(|(before, after)| before != after).count();
    let wanted = differences(&held, &memory)?.len();
    let is_same = old.header() == file.header() && wanted > 0 && changes == wanted;
    findings.holds(
        is_same,
        format!("the file changed in {changes} bytes, not in {wanted}"),
    );
    insert(
        &emulated,
        Some((&format!("{SETTINGS}/CARD.d750"), &file.to_bytes())),
    )
    .await?;
    import(&emulated, IMPORT_SETTINGS).await?;
    let found = find_radio(&emulated)
        .await?
        .read_memory(&everything())
        .await?;
    let others = differing(&in_file(&file, &found)?, &found, &card_import())?;
    findings.holds(
        others.is_empty(),
        format!("not as in the file at {others:x?}"),
    );
    findings.conclude()
}

/// A list of the radio, and what the library makes of it.
struct ListOnCard {
    export: [Key; 5],
    import: &'static [Key],
    folder: &'static str,
    /// Put records into the memory.
    fill: fn(&mut Configuration) -> TestResult,
    /// Take all records out of it.
    clear: fn(&mut Configuration) -> TestResult,
    /// The file that the library makes of the list in a memory.
    file: fn(&Configuration) -> Result<Vec<u8>, Failure>,
    /// What the radio writes for that file.
    exported: fn(&[u8]) -> Vec<u8>,
    /// A file with other records. The library imports it into the memory.
    import_into: fn(&mut Configuration) -> Result<Vec<u8>, Failure>,
    is_same: fn(&Configuration, &Configuration) -> Result<bool, Failure>,
}

/// The radio exports a list as the library makes a file of it, also when it is
/// empty. It imports a file of the library as the library does, and empties the
/// lists of D-STAR calls with it. It refuses a file without a row, and one as
/// some editors save it, and changes nothing then.
async fn there_and_back(list: &ListOnCard) -> TestResult {
    let files = tempfile::tempdir()?;
    let mut findings = Findings::default();
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let fill = list.fill;
    let _changed = radio
        .change_memory_with(files.path().join("new.d750"), &LISTS, move |memory| {
            fill(memory)?;
            lists::put(memory, 0x2_0000, &lists::received_call(*b"N0CALL  ", 5))?;
            memory.change_settings([Setting::SdCardSlot.to("Operation Panel")?])?;
            Ok(())
        })
        .await?;
    drop(radio);
    insert(&emulated, None).await?;
    let (path, exported) = export(&emulated, &list.export).await?;
    findings.holds(path.starts_with(list.folder), format!("the file {path}"));
    let filled = find_radio(&emulated)
        .await?
        .read_memory(&everything())
        .await?;
    let made = (list.file)(&filled)?;
    let is_same = (list.exported)(&made) == exported;
    findings.holds(is_same, "the radio writes another file than the library");

    let mut empty = filled.clone();
    (list.clear)(&mut empty)?;
    let empty = (list.file)(&empty)?;
    let mut expected = filled.clone();
    let other = (list.import_into)(&mut expected)?;
    let path = format!("{}/LIST.tsv", list.folder);
    for (what, refused) in [
        ("without a row", empty.clone()),
        ("in UTF-8 with a mark", in_utf_8(&other)?),
        ("with the high byte first", with_the_high_byte_first(&other)),
        ("with LF alone", with_line_feeds_alone(&other)),
    ] {
        insert(&emulated, Some((&path, &refused))).await?;
        try_to_import(&emulated, list.import, Duration::from_secs(15)).await?;
        let found = find_radio(&emulated)
            .await?
            .read_memory(&everything())
            .await?;
        let others = changed(&filled, &found)?;
        findings.holds(
            others.is_empty(),
            format!("a file {what} changed {others:x?}"),
        );
    }

    insert(&emulated, Some((&path, &other))).await?;
    import(&emulated, list.import).await?;
    let mut radio = find_radio(&emulated).await?;
    let found = radio.read_memory(&everything()).await?;
    let is_same = (list.is_same)(&expected, &found)?;
    findings.holds(is_same, "the radio makes other records than the library");
    let calls = RxHistory::read(&found)?.is_empty() && !RxHistory::read(&expected)?.is_empty();
    findings.holds(calls, "the import leaves the received calls");

    let _changed = radio
        .change_memory(files.path().join("empty.d750"), list.clear)
        .await?;
    drop(radio);
    insert(&emulated, None).await?;
    let (_path, exported) = export(&emulated, &list.export).await?;
    findings.holds(exported == empty, "the radio writes another empty file");
    findings.conclude()
}

/// The text of a list file, which is UTF-16 LE.
fn units(file: &[u8]) -> Vec<u16> {
    let (pairs, _rest) = file.as_chunks::<2>();
    pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
}

/// A list file in UTF-8. Its byte-order mark becomes that of UTF-8.
fn in_utf_8(file: &[u8]) -> Result<Vec<u8>, Failure> {
    Ok(String::from_utf16(&units(file))?.into_bytes())
}

/// A list file in UTF-16 BE.
fn with_the_high_byte_first(file: &[u8]) -> Vec<u8> {
    units(file).into_iter().flat_map(u16::to_be_bytes).collect()
}

/// A list file without the `CR` at the ends of its lines.
fn with_line_feeds_alone(file: &[u8]) -> Vec<u8> {
    let units = units(file).into_iter().filter(|unit| *unit != 0x0D);
    units.flat_map(u16::to_le_bytes).collect()
}

/// The file that the radio writes in place of `file`: it puts a NUL behind a
/// text that ends with `ā`.
fn with_nul_behind_a_macron(file: &[u8]) -> Vec<u8> {
    let units = units(file);
    let mut written = Vec::with_capacity(file.len());
    for (place, unit) in units.iter().enumerate() {
        written.extend(unit.to_le_bytes());
        let is_end = matches!(units.get(place + 1), Some(0x09 | 0x0D));
        if *unit == 0x0101 && is_end {
            written.extend([0, 0]);
        }
    }
    written
}

/// The names of the places of the repeaters below.
fn names(country: &str, group: &str) -> Result<RepeaterNames, Failure> {
    let mut names = RepeaterNames::new();
    names.set_region(RegionIndex::new(0)?, lists::text("Europa")?);
    let place = CountryIndex::new(0)?;
    names.set_country(place, lists::text(country)?);
    names.set_country_voice(place, VoiceCode::new("AUT")?);
    let place = GroupIndex::new(0)?;
    names.set_group(place, lists::text(group)?);
    names.set_group_voice(place, VoiceCode::new("W1")?);
    Ok(names)
}

/// Make hotspots of repeaters, which have a place and radios that take them.
fn hotspots(records: &mut [RepeaterRecord]) {
    for record in records {
        record.set_place(None);
        record.set_models(RepeaterModels::ALL);
    }
}

/// Repeaters or hotspots with something in every column.
fn records(kind: RepeaterListKind) -> Result<Vec<RepeaterRecord>, Failure> {
    let mut first = lists::repeater("Žofín", "W1AW   A", 145_250_000)?;
    first.set_sub_name(lists::text("Ångström")?);
    first.set_position(Some(RepeaterPosition {
        accuracy: PositionAccuracy::Approximate,
        latitude: Latitude::new(LatitudeHemisphere::North, Coordinate::new(48, 12, 4700)?)?,
        longitude: Longitude::new(LongitudeHemisphere::East, Coordinate::new(16, 22, 1200)?)?,
    }));
    first.set_utc_offset(UtcOffset::from_minutes(345)?);
    let mut second = lists::repeater("FM", "N0CALL B", 444_150_000)?;
    second.set_mode(RepeaterMode::FmNarrow);
    second.set_locked_out(true);
    let mut records = vec![first, second];
    if kind == RepeaterListKind::Hotspot {
        hotspots(&mut records);
    }
    Ok(records)
}

/// Other repeaters or hotspots. Only the radios of other countries take the
/// second repeater.
fn other_records(kind: RepeaterListKind) -> Result<Vec<RepeaterRecord>, Failure> {
    let mut first = lists::repeater("Ærø", "W1AW   C", 439_950_000)?;
    first.set_utc_offset(UtcOffset::from_minutes(-150)?);
    let mut second = lists::repeater("Elsewhere", "N0CALL D", 145_600_000)?;
    second.set_models(RepeaterModels {
        th_d74a: false,
        ..RepeaterModels::ALL
    });
    let mut records = vec![first, second];
    if kind == RepeaterListKind::Hotspot {
        hotspots(&mut records);
    }
    Ok(records)
}

fn entry(name: &str, callsign: &str, memo: &str) -> Result<CallsignEntry, Failure> {
    let callsign = DstarCallsign::new(callsign)?;
    Ok(CallsignEntry::new(
        lists::text(name)?,
        callsign,
        lists::text(memo)?,
    ))
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn repeaters_go_to_the_card_and_back() -> TestResult {
    const KIND: RepeaterListKind = RepeaterListKind::Repeater;
    there_and_back(&ListOnCard {
        export: [Key::Digit8, Key::Digit0, Key::Digit2, Key::Dial, Key::Dial],
        // The radio asks for which radios the list is. The mark is on its own.
        import: &[Key::Digit8, Key::Digit1, Key::Digit2, Key::Dial, Key::Dial],
        folder: REPEATERS,
        fill: |memory| {
            RepeaterList::from_records(KIND, records(KIND)?)?.store(memory)?;
            Ok(names("Österreich", "Łódź")?.store(memory)?)
        },
        clear: |memory| Ok(RepeaterList::new(KIND).store(memory)?),
        file: |memory| {
            let names = RepeaterNames::read(memory)?;
            Ok(RepeaterList::read(memory, KIND)?
                .to_repeater_list(&names)?
                .to_bytes()?)
        },
        exported: <[u8]>::to_vec,
        import_into: |memory| {
            let list = RepeaterList::from_records(KIND, other_records(KIND)?)?;
            let list = list.to_repeater_list(&names("Česko", "Praha")?)?;
            let import = memory.import_repeaters(&list)?;
            assert_eq!(
                (import.stored, import.for_other_radios),
                (1, 1),
                "{import:?}"
            );
            Ok(list.to_bytes()?)
        },
        is_same: |first, second| {
            let is_same = RepeaterList::read(first, KIND)? == RepeaterList::read(second, KIND)?;
            Ok(is_same && RepeaterNames::read(first)? == RepeaterNames::read(second)?)
        },
    })
    .await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn hotspots_go_to_the_card_and_back() -> TestResult {
    const KIND: RepeaterListKind = RepeaterListKind::Hotspot;
    there_and_back(&ListOnCard {
        export: [Key::Digit8, Key::Digit0, Key::Digit4, Key::Dial, Key::Dial],
        import: &[Key::Digit8, Key::Digit1, Key::Digit4, Key::Dial],
        folder: HOTSPOTS,
        fill: |memory| Ok(RepeaterList::from_records(KIND, records(KIND)?)?.store(memory)?),
        clear: |memory| Ok(RepeaterList::new(KIND).store(memory)?),
        file: |memory| {
            Ok(RepeaterList::read(memory, KIND)?
                .to_hotspot_list()?
                .to_bytes()?)
        },
        exported: <[u8]>::to_vec,
        import_into: |memory| {
            let list = RepeaterList::from_records(KIND, other_records(KIND)?)?;
            let list = list.to_hotspot_list()?;
            let import = memory.import_hotspots(&list)?;
            assert_eq!(import.stored, 2, "{import:?}");
            Ok(list.to_bytes()?)
        },
        is_same: |first, second| {
            Ok(RepeaterList::read(first, KIND)? == RepeaterList::read(second, KIND)?)
        },
    })
    .await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn callsigns_go_to_the_card_and_back() -> TestResult {
    there_and_back(&ListOnCard {
        export: [Key::Digit8, Key::Digit0, Key::Digit3, Key::Dial, Key::Dial],
        import: &[Key::Digit8, Key::Digit1, Key::Digit3, Key::Dial],
        folder: CALLSIGNS,
        fill: |memory| {
            let entries = vec![
                entry("Žofie", "W1AW", "with \"quotes\"")?,
                entry("Rūtā", "N0CALL B", "ends with ā")?,
                entry("", "W1AW/P", "")?,
            ];
            Ok(CallsignList::from_entries(entries)?.store(memory)?)
        },
        clear: |memory| Ok(CallsignList::new().store(memory)?),
        file: |memory| Ok(CallsignList::read(memory)?.to_card()?.to_bytes()?),
        exported: with_nul_behind_a_macron,
        import_into: |memory| {
            let entries = vec![
                entry("Øystein", "N0CALL C", "Å")?,
                entry("Name", "W1AW   D", "Memo")?,
            ];
            let list = CallsignList::from_entries(entries)?.to_card()?;
            let import = memory.import_callsigns(&list)?;
            assert_eq!(import.stored, 2, "{import:?}");
            Ok(list.to_bytes()?)
        },
        is_same: |first, second| Ok(CallsignList::read(first)? == CallsignList::read(second)?),
    })
    .await
}

/// [`Key::Ok`] is `[PF1]`. Outside the menu it selects the band in a new radio.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_key_for_ok_is_pf1() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let before = radio.get_frequency(Band::A).await?;
    press(&emulated, Key::Ok).await?;
    let after = radio.get_frequency(Band::A).await?;
    assert_ne!(
        before, after,
        "band A stays in the same range of frequencies"
    );
    Ok(())
}
