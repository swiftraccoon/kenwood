//! The files that the radio takes from its memory card. No command starts an
//! import, so somebody selects each file in the menu of the radio.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
use kenwood_tmd750::memory::repeater_list::{
    RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterNames, RepeaterRecord,
};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::types::DstarCallsign;
use kenwood_tmd750::{Configuration, D750File, Setting, Settings};
use tokio::time::{sleep, timeout};

use super::one_call::{changed_in, regions_with};
use super::person::{Deed, Guide, Person, Sitting, fill};
use super::person_parts::Part;
use super::person_steps::Step;
use super::{Failure, TestResult, lists};

/// The name of each list on the card.
pub(crate) const LIST_FILE: &str = "TEST.tsv";

/// The name of the file with all settings, channels and lists.
pub(crate) const SETTINGS_FILE: &str = "TEST.d750";

/// The folders of a card in which the radio looks for its files.
const SETTINGS: &str = "KENWOOD/TM-D750/SETTINGS/DATA";
const REPEATERS: &str = "KENWOOD/TM-D750/SETTINGS/RPT_LIST";
const CALLSIGNS: &str = "KENWOOD/TM-D750/SETTINGS/CALLSIGN_LIST";
const HOTSPOTS: &str = "KENWOOD/TM-D750/SETTINGS/HOTSPOT_LIST";

/// How long the radio may examine a card after it has started.
const EXAMINED: Duration = Duration::from_secs(15);

/// The files on the card, with their folders: the repeaters, the callsigns, the
/// hotspots and the settings.
pub(crate) fn files() -> [String; 4] {
    [
        format!("{REPEATERS}/{LIST_FILE}"),
        format!("{CALLSIGNS}/{LIST_FILE}"),
        format!("{HOTSPOTS}/{LIST_FILE}"),
        format!("{SETTINGS}/{SETTINGS_FILE}"),
    ]
}

/// The file for Menu 812 with the repeaters that `memory` holds.
fn repeaters(memory: &Configuration) -> Result<Vec<u8>, Failure> {
    let list = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
    let names = RepeaterNames::read(memory)?;
    Ok(list.to_repeater_list(&names)?.to_bytes()?)
}

/// The file for Menu 813 with its callsigns.
fn callsigns(memory: &Configuration) -> Result<Vec<u8>, Failure> {
    Ok(CallsignList::read(memory)?.to_card()?.to_bytes()?)
}

/// The file for Menu 814 with its hotspots.
fn hotspots(memory: &Configuration) -> Result<Vec<u8>, Failure> {
    let list = RepeaterList::read(memory, RepeaterListKind::Hotspot)?;
    Ok(list.to_hotspot_list()?.to_bytes()?)
}

/// Make the files in the folder `card`, each where the radio looks for it.
///
/// The lists are those of `own`, each with a line more. The file with the
/// settings is a backup of the radio with made-up lists, without the networks
/// and the paired devices of its owner. Menu 850 has the value of `own` there.
/// The radio keeps those lists: the caller puts everything back.
pub(crate) async fn make_files<H: ControlHost>(
    sitting: &mut Sitting<'_, H>,
    own: &Configuration,
    card: &Path,
) -> TestResult {
    let [repeater_file, callsign_file, hotspot_file, settings_file] =
        files().map(|file| card.join(file));
    let mut longer = own.clone();
    add_a_line(&mut longer)?;
    for (path, bytes) in [
        (repeater_file, repeaters(&longer)?),
        (callsign_file, callsigns(&longer)?),
        (hotspot_file, hotspots(&longer)?),
    ] {
        std::fs::create_dir_all(path.parent().ok_or("a folder")?)?;
        std::fs::write(path, bytes)?;
    }
    let slot = Settings::new(own.clone())?.get(Setting::SdCardSlot);
    let slot = Setting::SdCardSlot.to(slot)?;
    let made_up = move |memory: &mut Configuration| {
        fill(memory)?;
        memory.change_settings([slot])?;
        Ok(())
    };
    sitting.change(made_up).await?;
    std::fs::create_dir_all(settings_file.parent().ok_or("a folder")?)?;
    let radio = sitting.radio().await?;
    let _saved = radio.back_up_for_card(settings_file).await?;
    Ok(())
}

/// Add a made-up repeater, hotspot and callsign to the lists. In a full list it
/// takes the place of the last line.
fn add_a_line(memory: &mut Configuration) -> TestResult {
    let hotspot = DstarCallsign::with_module("N0CALL", 'B')?;
    let mut hotspot = RepeaterRecord::hotspot(hotspot, RepeaterFrequency::new(433_612_500)?);
    hotspot.set_name(lists::text("Made up")?);
    for (kind, mut record) in [
        (
            RepeaterListKind::Repeater,
            lists::repeater("Made up", "N0CALL C", 145_350_000)?,
        ),
        (RepeaterListKind::Hotspot, hotspot),
    ] {
        let mut list = RepeaterList::read(memory, kind)?;
        let end = list.iter().next_back();
        if let Some((slot, place)) = end.map(|(slot, record)| (slot, record.place())) {
            // The file has the names of a place only with a repeater there.
            record.set_place(place);
            if list.len() == usize::from(kind.capacity()) {
                let _last = list.remove(slot);
            }
        }
        let _slot = list.push(record)?;
        list.store(memory)?;
    }

    let mut list = CallsignList::read(memory)?;
    let callsign = DstarCallsign::new("N0CALL")?;
    let entry = CallsignEntry::new(lists::text("Made up")?, callsign, lists::text("a test")?);
    if list.push(entry.clone()).is_err() {
        let end = list.iter().next_back().map(|(slot, _entry)| slot);
        let _last = end.and_then(|slot| list.remove(slot));
        let _slot = list.push(entry)?;
    }
    list.store(memory)?;
    Ok(())
}

/// The radio takes three lists and then a file with all settings, channels and
/// lists, and stores what the files hold.
pub(crate) async fn the_radio_takes_the_files<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let Some(card) = sitting.card else {
        println!("This check needs files on the card, and there are none.");
        return;
    };
    let [repeater_file, callsign_file, hotspot_file, settings_file] =
        files().map(|file| card.join(file));
    let mut is_seen = false;
    let find = async |guide: &mut Guide<'_, P>| {
        is_seen = sees_its_card(sitting, &settings_file).await?;
        guide.holds(is_seen, "the card with the files is not in the radio");
        Ok(())
    };
    guide.part(Part::CardSeen, find).await;
    if !is_seen {
        return;
    }

    let list = |file: PathBuf, make: fn(&Configuration) -> Result<Vec<u8>, Failure>| {
        move |now: &Configuration| Ok(other_lines(&std::fs::read(&file)?, &make(now)?))
    };
    let deeds = vec![
        Deed::new(
            Part::RepeaterFile,
            Step::ImportRepeaters,
            list(repeater_file, repeaters),
        ),
        Deed::new(
            Part::CallsignFile,
            Step::ImportCallsigns,
            list(callsign_file, callsigns),
        ),
        Deed::new(
            Part::HotspotFile,
            Step::ImportHotspots,
            list(hotspot_file, hotspots),
        ),
    ];
    guide.together(deeds, async || sitting.read().await).await;

    let import = async |guide: &mut Guide<'_, P>| {
        guide.asks(&Step::ImportSettings).await?;
        let now = sitting.read().await?;
        for difference in not_as_in(&settings_file, &now)? {
            guide.holds(false, difference);
        }
        Ok(())
    };
    guide.part(Part::SettingsFile, import).await;
}

/// Let the radio use the slot that the file names, and see whether a card is in
/// it.
async fn sees_its_card<H: ControlHost>(
    sitting: &mut Sitting<'_, H>,
    file: &Path,
) -> Result<bool, Failure> {
    let slot = Settings::from_d750(&std::fs::read(file)?)?.get(Setting::SdCardSlot);
    let slot = Setting::SdCardSlot.to(slot)?;
    let use_it = |memory: &mut Configuration| Ok(memory.change_settings([slot])?);
    sitting.change(use_it).await?;
    let mut radio = sitting.connect().await?;
    let is_ready = async {
        while !radio.get_memory_card_ready().await? {
            sleep(Duration::from_millis(250)).await;
        }
        Ok::<_, Failure>(())
    };
    let seen = timeout(EXAMINED, is_ready).await;
    radio.close().await?;
    match seen {
        Ok(seen) => seen.map(|()| true),
        Err(_late) => Ok(false),
    }
}

/// Which lines of a list differ, by their numbers: the lists have callsigns.
fn other_lines(wanted: &[u8], found: &[u8]) -> Vec<String> {
    let lines = |bytes: &[u8]| bytes.split(|byte| *byte == b'\n').count();
    let pairs = wanted
        .split(|byte| *byte == b'\n')
        .zip(found.split(|byte| *byte == b'\n'));
    let mut others = (1..).zip(pairs).filter(|(_, (one, other))| one != other);
    let first = others.next();
    let mut wrong = Vec::new();
    if lines(wanted) != lines(found) {
        wrong.push(format!(
            "the list has {} lines, and the file {}",
            lines(found),
            lines(wanted)
        ));
    }
    if let Some((number, _)) = first {
        wrong.push(format!(
            "{} lines are not as in the file, the first is line {number}",
            others.count() + 1
        ));
    }
    wrong
}

/// What of `now` is not as in the file, by the names of settings and by
/// addresses. An import empties the lists of D-STAR calls.
fn not_as_in(file: &Path, now: &Configuration) -> Result<Vec<String>, Failure> {
    let wanted = Configuration::from_d750(&D750File::from_bytes(&std::fs::read(file)?)?)?;
    let settings = Settings::new(wanted.clone())?.differences(&Settings::new(now.clone())?);
    let mut wrong: Vec<_> = settings.iter().map(ToString::to_string).collect();
    let changed = changed_in(&wanted, now, &regions_with(&wanted.parts()))?;
    if wrong.is_empty() && !changed.is_empty() {
        wrong.push(format!("the memory differs at {changed:?}"));
    }
    let calls = [
        RxHistory::read(now)?.is_empty(),
        TxHistory::read(now)?.is_empty(),
        LinkHistory::read(now)?.is_empty(),
    ];
    if calls != [true; 3] {
        wrong.push(format!("the lists of D-STAR calls are empty: {calls:?}"));
    }
    Ok(wrong)
}
