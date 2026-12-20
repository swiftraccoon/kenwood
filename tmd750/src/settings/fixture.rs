//! A made-up radio for tests, set as it leaves the factory.

use std::error::Error;

use super::view::Settings;
use super::{Change, Setting};
use crate::memory::configuration::fixture::identity;
use crate::memory::{Configuration, PatchPlanner};
use crate::protocol::mcp::regions::menu_regions;
use crate::types::{Profile, Region};

/// A radio in PM Off with every factory default the table states, no channel
/// stored, and miles in Menu 970.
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
    let configuration = Configuration::from_pages(identity()?, blank)?;
    let mut defaults = vec![
        Setting::ActiveProfile.to("PM Off")?,
        Setting::Language.to("English")?,
    ];
    for profile in Profile::ALL {
        defaults.push(
            Setting::SpeedDistanceUnits
                .to("mi/h, mile")?
                .in_profile(profile),
        );
    }
    for setting in Setting::ALL {
        let Some(default) = setting.factory_default() else {
            continue;
        };
        for profile in Profile::ALL {
            defaults.push(setting.to(default)?.in_profile(profile));
        }
    }
    Ok(Settings::new(stored(&configuration, &defaults)?)?)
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
