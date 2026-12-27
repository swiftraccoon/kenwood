//! Every setting in every profile: the library plans it, the radio keeps it
//! after a restart, and the commands report it.
//!
//! A round gives every setting another value, a different one in each profile.
//! After all rounds each setting has had every value that [`values`] lists for
//! it, in two profiles where each profile has a value of its own. A round
//! leaves out what does not go together with its other values, and what ends
//! the commands where the checks send them.

use kenwood_tmd750::settings::{Plan, PlanError, Settings, Value};
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::{Change, Profile, Radio, Setting};
use kenwood_transport::Transport;

use super::values::values;
use super::{Failure, Findings};

/// How many profiles there are.
const PROFILES: usize = Profile::ALL.len();
/// In how many profiles each value is tried.
pub(crate) const PROFILES_FOR_A_VALUE: usize = 2;

/// How many rounds it takes until every setting has had all its values.
pub(crate) fn rounds() -> usize {
    Setting::ALL
        .iter()
        .map(|setting| {
            let count = values(*setting).len();
            if setting.is_per_profile() {
                count.div_ceil(PROFILES) * PROFILES_FOR_A_VALUE
            } else {
                count
            }
        })
        .max()
        .unwrap_or(0)
}

/// Which of `count` values a profile gets in a round for the setting at
/// `position`.
///
/// A pass of some rounds has all the values, and the next pass gives each value
/// to another profile. Every two passes move the settings against one another,
/// so that two of them do not always meet with the same pair of values.
fn place(round: usize, position: usize, profile: Profile, count: usize) -> usize {
    let length = count.div_ceil(PROFILES);
    let pass = round / length;
    let profile = (usize::from(profile.index()) + pass) % PROFILES;
    let shift = position >> (pass / 2 % 9);
    (round % length * PROFILES + profile + shift) % count
}

/// The changes of a round, with the permission to transmit and to disconnect.
pub(crate) fn changes(round: usize) -> Result<Vec<Change>, Failure> {
    let mut changes = Vec::new();
    for (position, setting) in Setting::ALL.iter().copied().enumerate() {
        let values = values(setting);
        let change = |place: usize| -> Result<Change, Failure> {
            let value = values.get(place).ok_or("nothing to try")?;
            Ok(setting.to(value)?.allow_transmit().allow_disconnect())
        };
        if setting.is_per_profile() {
            for profile in Profile::ALL {
                let place = place(round, position, profile, values.len());
                changes.push(change(place)?.in_profile(profile));
            }
        } else {
            changes.push(change(round % values.len())?);
        }
    }
    // A slow rate of one minute (Menu 531) goes together with few fast rates
    // (Menu 532): the shortest of them fits.
    let shortest = Setting::AprsSmartBeaconingFastRate.to("10 sec")?;
    fit(&mut changes, &shortest, |setting, value| {
        setting == Setting::AprsSmartBeaconingSlowRate && *value == "1 min"
    });
    // In Direct Mode and in Terminal Mode the radio turns off a TNC on band A.
    let no_tnc = Setting::TncMode.to("Off")?;
    fit(&mut changes, &no_tnc, |setting, value| {
        setting == Setting::DvGatewayMode && *value != "Off"
    });
    Ok(changes)
}

/// Make `fitting` the change of its setting in each profile that gets a value
/// with which no other goes together.
fn fit(changes: &mut [Change], fitting: &Change, demands_it: impl Fn(Setting, &Value) -> bool) {
    let profiles: Vec<_> = changes
        .iter()
        .filter(|change| demands_it(change.setting(), change.value()))
        .map(Change::profile)
        .collect();
    for change in changes {
        let profile = change
            .profile()
            .filter(|_| profiles.contains(&change.profile()));
        if let Some(profile) = profile.filter(|_| change.setting() == fitting.setting()) {
            *change = fitting.clone().in_profile(profile);
        }
    }
}

/// Plan those of the changes that go together, and with which the radio takes
/// commands at `interface`.
pub(crate) fn plan(
    settings: &Settings,
    mut changes: Vec<Change>,
    interface: Interface,
) -> Result<(Vec<Change>, Plan), Failure> {
    let recalled = changes
        .iter()
        .find(|change| change.setting() == Setting::ActiveProfile);
    let in_use: Profile = match recalled {
        Some(change) => change.value().as_str().parse()?,
        None => settings.active_profile(),
    };
    loop {
        let (setting, profile, is_taken) = match settings.plan(changes.clone()) {
            Ok(plan) => match plan.after().port_taken_by(interface) {
                None => return Ok((changes, plan)),
                Some(setting) => (setting, Some(in_use), true),
            },
            Err(PlanError::Rule {
                setting, profile, ..
            }) => (setting, Some(profile.unwrap_or(in_use)), false),
            Err(PlanError::Units { setting, .. }) => (setting, None, false),
            Err(error) => return Err(error.into()),
        };
        let is_meant = |change: &Change| {
            let is_other = |profile| change.profile().is_some_and(|other| other != profile);
            change.setting() == setting && !profile.is_some_and(is_other)
        };
        let count = changes.len();
        changes.retain(|change| !is_meant(change));
        if changes.len() == count {
            return Err(format!("no change of {setting} is left to take out").into());
        }
        if is_taken {
            // It may be so since another round, so it is taken back.
            let value = match setting {
                Setting::Bluetooth => "On",
                _ => setting.factory_default().ok_or("no factory default")?,
            };
            let change = setting.to(value)?;
            changes.push(if setting.is_per_profile() {
                change.in_profile(in_use)
            } else {
                change
            });
        }
    }
}

/// Whether the radio holds the wanted value, which may be a number without its
/// unit.
pub(crate) fn is_held(found: &Value, wanted: &Value) -> bool {
    let is_same_number =
        wanted.unit().is_none() && wanted.number().is_some() && wanted.number() == found.number();
    found == wanted || is_same_number
}

/// Compare what the radio holds after its restart: every changed setting has
/// its value, and nothing else is different from the plan.
pub(crate) fn compare(
    round: usize,
    changes: &[Change],
    plan: &Plan,
    after: &Settings,
    findings: &mut Findings,
) {
    for change in changes {
        let (setting, wanted) = (change.setting(), change.value());
        let found = change.profile().map_or_else(
            || after.get(setting),
            |profile| after.get_in(setting, profile),
        );
        let profile = change.profile();
        findings.holds(
            is_held(&found, wanted),
            format!("round {round}, {setting} in {profile:?}: {found} instead of {wanted}"),
        );
    }
    for difference in plan.after().differences(after) {
        findings.holds(
            false,
            format!("round {round}, after a restart: {difference}"),
        );
    }
}

/// Every setting that has a command reports by it what the memory holds, and so
/// does DV Gateway Mode, which a command only reads.
pub(crate) async fn compare_commands<T: Transport>(
    radio: &mut Radio<T>,
    round: usize,
    settings: &Settings,
    findings: &mut Findings,
) {
    for setting in Setting::ALL.iter().copied() {
        if setting.has_command() {
            let what = format!("round {round}, {setting} by command");
            let found = radio.get_setting(setting).await;
            findings.equal(what, found, &settings.get(setting));
        }
    }
    let what = format!("round {round}, DV Gateway Mode by command");
    let mode = radio.get_dv_gateway_mode().await;
    findings.equal(what, mode, &settings.dv_gateway_mode());
}
