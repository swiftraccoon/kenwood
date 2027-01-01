//! A made-up radio for tests, set as it leaves the factory.

use std::error::Error;

use super::view::{Settings, one_band_shown, places};
use super::{Accepts, Change, Setting};
use crate::memory::configuration::fixture::identity;
use crate::memory::{Configuration, PatchPlanner};
use crate::protocol::mcp::regions::menu_regions;
use crate::types::{Profile, Region};

/// A radio with six new profiles, every factory default the table states, and
/// no channel stored.
pub(crate) fn factory() -> Result<Settings, Box<dyn Error>> {
    let blank = menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .map(|page| {
            let global = page.address().as_u32() < 0x5_0000;
            let mut bytes = vec![if global { 0xFF } else { 0 }; page.len()];
            if let Some(format) = bytes.get_mut(2).filter(|_| page.address().as_u32() == 8) {
                *format = 0;
            }
            (page, bytes)
        });
    let mut configuration = Configuration::from_pages(identity()?, blank)?;
    for profile in Profile::ALL {
        configuration.reset_profile(profile)?;
    }
    // Auto PM Store is no setting of PM Off, so a reset leaves this byte alone.
    configuration.put(0x5_1418, &[1])?;
    let shared = Setting::ALL
        .iter()
        .filter(|setting| !setting.is_per_profile());
    let defaults = shared
        .filter_map(|setting| Some(setting.to(setting.factory_default()?)))
        .collect::<Result<Vec<Change>, _>>()?;
    Ok(Settings::new(stored(&configuration, &defaults)?)?)
}

/// A change of every setting to a value that PM Off does not hold in
/// `settings`: one in PM Off, PM2 and PM4, and where there is another, that one
/// in the other profiles.
pub(crate) fn other_values(settings: &Settings) -> Result<Vec<Change>, Box<dyn Error>> {
    let samples = [
        "Off",
        "On",
        "2",
        "3",
        "10",
        "123",
        "A",
        "1.0.0.4",
        "255.255.0.0",
        "S 1",
        "/>",
        "+1",
        "1",
        "N0CALL B",
        "http://example.com/hosts.txt",
    ];
    let mut changes = Vec::new();
    for setting in Setting::ALL {
        let words = match setting.accepts() {
            Accepts::Choice(choices) => choices.iter().collect::<Vec<_>>(),
            _ => samples.to_vec(),
        };
        let mut others = words
            .into_iter()
            .filter_map(|word| setting.to(word).ok())
            .filter(|change| change.stored != settings.stored(*setting, Profile::PmOff));
        let first = others.next().ok_or_else(|| format!("{setting}"))?;
        if setting.is_per_profile() {
            let second = others.next().unwrap_or_else(|| first.clone());
            for (place, profile) in Profile::ALL.into_iter().enumerate() {
                let change = if place % 2 == 0 { &first } else { &second };
                changes.push(change.clone().in_profile(profile));
            }
        } else {
            changes.push(first);
        }
    }
    Ok(changes)
}

/// `configuration` with `changes` stored without any check.
pub(crate) fn stored(
    configuration: &Configuration,
    changes: &[Change],
) -> Result<Configuration, Box<dyn Error>> {
    let mut configuration = configuration.clone();
    let mut planner = PatchPlanner::new();
    for change in changes {
        let profile = change.profile().unwrap_or(Profile::PmOff);
        let fields = change.setting().spec().kind.fields();
        for (field, value) in fields.iter().zip(&change.stored) {
            let _planner = planner.set(field, Some(profile), value.as_field_value())?;
        }
    }
    planner.finish()?.apply(&mut configuration)?;
    Ok(configuration)
}

/// `settings` with one band on the display in PM Off.
pub(crate) fn with_one_band(settings: &Settings) -> Result<Settings, Box<dyn Error>> {
    let mut configuration = settings.configuration().clone();
    configuration.put(one_band_shown(Profile::PmOff).start(), &[1])?;
    Ok(Settings::new(configuration)?)
}

/// `settings` with every bit of `changed` on in each profile, as in an erased
/// memory.
pub(crate) fn with_every_bit(
    settings: &Settings,
    changed: &[Setting],
) -> Result<Settings, Box<dyn Error>> {
    let mut configuration = settings.configuration().clone();
    let everywhere = |setting: &Setting| Profile::ALL.map(|profile| (*setting, profile));
    for (setting, profile) in changed.iter().flat_map(everywhere) {
        for (region, mask) in places(setting, profile) {
            for byte in configuration.bytes_mut(region)? {
                *byte |= mask;
            }
        }
    }
    Ok(Settings::new(configuration)?)
}
