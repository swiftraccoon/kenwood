//! What the keys of the radio store, as the library reads it. The radio is read
//! before and after, and nothing else in the same list may be different.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::position::PositionMemory;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::{Channels, Configuration, Profile, Setting, Settings};

use super::Failure;
use super::person::{Deed, Guide, Person, Sitting, fill};
use super::person_parts::Part;
use super::person_steps::Step;

/// The name to type: the first letters of the keys 2, 3 and 4.
pub(crate) const TYPED: &str = "adg";

/// The position to choose as the target point.
pub(crate) const TARGET: &str = "BELOW SEA";

/// Compares the radio before and after a deed, and says what is wrong.
type Judge = fn(&Configuration, &Configuration) -> Result<Vec<String>, Failure>;

/// The library reads a position, a target point, a hotspot, a locked out
/// repeater, a name and a profile that somebody stored with the keys.
pub(crate) async fn the_library_reads_it<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let filled = |memory: &mut Configuration| {
        fill(memory)?;
        Ok((memory.clone(), other_profile(memory)?))
    };
    let set_up = guide.prepares(async || sitting.change(filled).await).await;
    let Some((before, profile)) = set_up else {
        return;
    };
    let compare = |judge: Judge| {
        let before = &before;
        move |now: &Configuration| judge(before, now)
    };
    let deeds = vec![
        Deed::new(
            Part::StoredPosition,
            Step::StorePosition,
            compare(a_station_is_copied),
        ),
        Deed::new(Part::Target, Step::SetTarget, compare(a_target_is_set)),
        Deed::new(
            Part::Hotspot,
            Step::NameHotspot,
            compare(a_hotspot_is_named),
        ),
        Deed::new(
            Part::Lockout,
            Step::LockRepeater,
            compare(a_repeater_is_locked_out),
        ),
        Deed::new(
            Part::CallName,
            Step::NameCallChannel,
            compare(a_call_channel_is_named),
        ),
        Deed::new(
            Part::Profile,
            Step::StoreProfile(profile),
            compare(a_profile_is_stored),
        ),
    ];
    guide.together(deeds, async || sitting.read().await).await;
}

/// A profile that is not in use.
fn other_profile(memory: &Configuration) -> Result<Profile, Failure> {
    Ok(match memory.active_profile()? {
        Profile::Pm1 => Profile::Pm2,
        _ => Profile::Pm1,
    })
}

/// The texts whose condition does not hold.
fn unless<const N: usize>(conditions: [(bool, &str); N]) -> Vec<String> {
    let wrong = conditions.into_iter().filter(|(holds, _)| !holds);
    wrong.map(|(_, what)| what.to_owned()).collect()
}

/// What is wrong with the one line of a list that has to be new or different.
/// `judge` gets the line as it was and as it is.
fn the_change<K: Copy + Eq + Hash, V: PartialEq>(
    before: impl Iterator<Item = (K, V)>,
    now: impl Iterator<Item = (K, V)>,
    judge: impl FnOnce(Option<&V>, &V) -> Vec<String>,
) -> Vec<String> {
    let before: HashMap<K, V> = before.collect();
    let now: HashMap<K, V> = now.collect();
    let lines: HashSet<&K> = before.keys().chain(now.keys()).collect();
    let is_other = |line: &&K| before.get(line) != now.get(line);
    let changed: Vec<_> = lines.into_iter().filter(is_other).collect();
    match changed.as_slice() {
        [] => vec!["nothing was stored".to_owned()],
        [line] => now.get(line).map_or_else(
            || vec!["a line of the list is gone".to_owned()],
            |new| judge(before.get(line), new),
        ),
        lines => vec![format!(
            "{} lines of the list changed, not one",
            lines.len()
        )],
    }
}

/// The radio copied its only APRS station into the position memory.
fn a_station_is_copied(
    before: &Configuration,
    now: &Configuration,
) -> Result<Vec<String>, Failure> {
    let stations = AprsStations::read(before)?;
    let station = stations.get(0).ok_or("the station list is empty")?;
    let (old, new) = (PositionMemory::read(before)?, PositionMemory::read(now)?);
    Ok(the_change(old.iter(), new.iter(), |old, new| {
        unless([
            (old.is_none(), "it took the place of another position"),
            (
                new.name().to_string() == station.name(),
                "it does not have the name of the station",
            ),
            (
                new.place().is_some() && new.place() == station.place(),
                "it is not where the station is",
            ),
            (
                new.symbol() == station.symbol(),
                "it does not have the symbol of the station",
            ),
            (new.time_utc().is_some(), "it has no time"),
        ])
    }))
}

/// The profile in use has the position [`TARGET`] as its target point.
fn a_target_is_set(_before: &Configuration, now: &Configuration) -> Result<Vec<String>, Failure> {
    let positions = PositionMemory::read(now)?;
    let target = positions.target(now.active_profile()?);
    let target = target.and_then(|number| positions.get(number));
    let name = target.map(|position| position.name().to_string());
    Ok(unless([(
        name.as_deref() == Some(TARGET),
        "another position is the target point",
    )]))
}

/// One hotspot has the typed letters behind its name, and is as before
/// otherwise. The radio has written all of it again.
fn a_hotspot_is_named(before: &Configuration, now: &Configuration) -> Result<Vec<String>, Failure> {
    let read = |memory| RepeaterList::read(memory, RepeaterListKind::Hotspot);
    let (old, new) = (read(before)?, read(now)?);
    Ok(the_change(old.iter(), new.iter(), |old, new| {
        let name = old.map(|old| format!("{}{TYPED}", old.name()));
        let renamed = old.map(|old| {
            let mut record = (*old).clone();
            record.set_name(new.name());
            record
        });
        unless([
            (
                name == Some(new.name().to_string()),
                "its name is not the old one with the typed letters",
            ),
            (renamed.as_ref() == Some(*new), "more than the name changed"),
        ])
    }))
}

/// One repeater is locked out, and is as before otherwise.
fn a_repeater_is_locked_out(
    before: &Configuration,
    now: &Configuration,
) -> Result<Vec<String>, Failure> {
    let read = |memory| RepeaterList::read(memory, RepeaterListKind::Repeater);
    let (old, new) = (read(before)?, read(now)?);
    Ok(the_change(old.iter(), new.iter(), |old, new| {
        let locked_out = old.map(|old| {
            let mut record = (*old).clone();
            record.set_locked_out(true);
            record
        });
        unless([
            (new.is_locked_out(), "the repeater is not locked out"),
            (
                locked_out.as_ref() == Some(*new),
                "more than the lockout changed",
            ),
        ])
    }))
}

/// One CALL channel has the typed letters behind its name, and is as before
/// otherwise.
fn a_call_channel_is_named(
    before: &Configuration,
    now: &Configuration,
) -> Result<Vec<String>, Failure> {
    let read = |memory| {
        let channels = Channels::read(memory)?;
        let entries = channels.call_channels();
        let entries = entries.map(|entry| entry.map(|entry| (entry.channel(), entry)));
        Ok::<_, Failure>(entries.collect::<Result<Vec<_>, _>>()?)
    };
    let (old, new) = (read(before)?, read(now)?);
    Ok(the_change(old.into_iter(), new.into_iter(), |old, new| {
        let name = old.map(|old| format!("{}{TYPED}", old.name()));
        unless([
            (
                name == Some(new.name().to_string()),
                "its name is not the old one with the typed letters",
            ),
            (
                old.map(|old| old.record()) == Some(new.record()),
                "more than the name changed",
            ),
        ])
    }))
}

/// The other profile has every setting of the one in use, but its own Power-on
/// Message as before.
fn a_profile_is_stored(
    before: &Configuration,
    now: &Configuration,
) -> Result<Vec<String>, Failure> {
    let profile = other_profile(before)?;
    let (old, new) = (Settings::new(before.clone())?, Settings::new(now.clone())?);
    let changed = old.differences(&new);
    if !changed.iter().any(|one| one.profile() == Some(profile)) {
        return Ok(vec!["the profile is as before".to_owned()]);
    }
    let in_both = new.iter().filter(|(setting, _)| setting.is_per_profile());
    let others = in_both.filter_map(|(setting, value)| {
        let stored = new.get_in(setting, profile);
        let wanted = match setting {
            Setting::PowerOnMessage => old.get_in(setting, profile),
            _ => value,
        };
        (stored != wanted).then(|| format!("{setting} is {stored}, not {wanted}"))
    });
    Ok(others.collect())
}
