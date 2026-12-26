//! Every setting in every profile: the library plans it, the firmware keeps it
//! after a restart, and the commands report it.
//!
//! A round gives every setting another value, a different one in each profile.
//! After all rounds each setting has had every value that [`values`] lists for
//! it, in two profiles where each profile has a value of its own. A round leaves
//! out what does not go together with its other values, and what takes the port
//! of the test away.

use std::collections::{BTreeMap, BTreeSet};

use kenwood_tmd750::settings::{Plan, PlanError, Settings, Value};
use kenwood_tmd750::types::{CatMemoryChannelRecord, MemoryChannelAddress};
use kenwood_tmd750::{Change, Channels, Market, Profile, Setting, UsbRole};
use tmd750_emu::radio::{EmulatedRadio, Port};

use crate::channels::plain;
use crate::support::{
    Failure, Findings, TestResult, connect, read_memory, switch_on, write_memory,
};
use crate::values::values;

/// The tests share the rounds out, and run at the same time.
const SHARES: usize = 8;
/// How many profiles there are.
const PROFILES: usize = Profile::ALL.len();
/// In how many profiles each value is tried.
const PROFILES_FOR_A_VALUE: usize = 2;

/// How many rounds it takes until every setting has had all its values.
fn rounds() -> usize {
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

/// The rounds of a share.
fn rounds_of(share: usize) -> impl Iterator<Item = usize> {
    (share..rounds()).step_by(SHARES)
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

/// The changes of a round.
fn changes(round: usize) -> Result<Vec<Change>, Failure> {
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
    fit_fast_rates(&mut changes)?;
    Ok(changes)
}

/// A slow rate of one minute (Menu 531) goes together with few fast rates
/// (Menu 532), so a profile that gets it gets the shortest of them too.
fn fit_fast_rates(changes: &mut [Change]) -> Result<(), Failure> {
    let one_minute = Setting::AprsSmartBeaconingSlowRate.to("1 min")?;
    let shortest = Setting::AprsSmartBeaconingFastRate.to("10 sec")?;
    let is_meant = |change: &&Change| {
        change.setting() == one_minute.setting() && change.value() == one_minute.value()
    };
    let profiles: Vec<_> = changes
        .iter()
        .filter(is_meant)
        .map(Change::profile)
        .collect();
    for change in changes {
        let profile = change
            .profile()
            .filter(|_| profiles.contains(&change.profile()));
        if let Some(profile) = profile.filter(|_| change.setting() == shortest.setting()) {
            *change = shortest.clone().in_profile(profile);
        }
    }
    Ok(())
}

/// Plan the changes that go together, and that leave the port of this test to
/// the commands.
fn plan(settings: &Settings, round: usize) -> Result<(Vec<Change>, Plan), Failure> {
    let mut changes = changes(round)?;
    let recalled = changes
        .iter()
        .find(|change| change.setting() == Setting::ActiveProfile)
        .ok_or("no profile")?;
    let in_use: Profile = recalled.value().as_str().parse()?;
    loop {
        let (setting, profile, is_taken) = match settings.plan(changes.clone()) {
            Ok(plan) => match plan.after().port_taken_by(UsbRole::OperationPanel) {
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
            return Err(format!("round {round} has no change of {setting}").into());
        }
        if is_taken {
            // It may have the port since another round, so it is turned off.
            let off = setting.to(setting.factory_default().ok_or("no factory default")?)?;
            changes.push(if setting.is_per_profile() {
                off.in_profile(in_use)
            } else {
                off
            });
        }
    }
}

/// Whether the radio holds the wanted value, which may be a number without its
/// unit.
fn is_held(found: &Value, wanted: &Value) -> bool {
    let is_same_number =
        wanted.unit().is_none() && wanted.number().is_some() && wanted.number() == found.number();
    found == wanted || is_same_number
}

/// One round on a radio, which holds `before`. Returns what it holds after.
async fn check_round(
    emulated: &EmulatedRadio,
    before: &Settings,
    round: usize,
    findings: &mut Findings,
) -> Result<Settings, Failure> {
    let (changes, plan) = plan(before, round)?;
    let after = write_memory(emulated, plan.guarded_replacements()).await?;
    let after = Settings::new(after)?;
    for change in &changes {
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
    for difference in plan.after().differences(&after) {
        findings.holds(
            false,
            format!("round {round}, after a restart: {difference}"),
        );
    }
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    for setting in Setting::ALL.iter().copied() {
        if setting.has_command() {
            let what = format!("round {round}, {setting} by command");
            findings.equal(what, radio.get_setting(setting).await, &after.get(setting));
        }
    }
    Ok(after)
}

/// What the table says about a new radio is what the firmware stores when it
/// starts for the first time.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_radio_holds_the_factory_defaults() -> TestResult {
    let memory = read_memory(&switch_on()?).await?;
    let mut findings = Findings::default();
    let radio_type = &memory.identity().radio_type;
    findings.holds(
        radio_type.market() == Some(Market::K)
            && radio_type.model_code() == Some(2)
            && radio_type.has_repeater_functions() == Some(true),
        format!("the emulated radio is a TM-D750A, but reports {radio_type}"),
    );
    // These depend on the market.
    let of_the_market = [
        (Setting::TimeZone, "UTC-05:00"),
        (Setting::SpeedDistanceUnits, "mi/h, mile"),
        (Setting::AltitudeRainUnits, "feet, inch"),
        (Setting::TemperatureUnit, "°F"),
    ];
    let settings = Settings::new(memory)?;
    for setting in Setting::ALL.iter().copied() {
        for profile in Profile::ALL {
            let default = setting.factory_default_in(profile).or_else(|| {
                let (_, value) = of_the_market.iter().find(|(other, _)| *other == setting)?;
                Some(value)
            });
            let wanted = setting.to(default.ok_or("no factory default")?)?;
            let found = settings.get_in(setting, profile);
            findings.holds(
                is_held(&found, wanted.value()),
                format!(
                    "{setting} in {profile}: {found} instead of {}",
                    wanted.value()
                ),
            );
        }
    }
    findings.conclude()
}

/// Switch on a radio, and store a frequency in the channel Pri, without which
/// Priority Scan cannot be turned on.
async fn prepared_radio() -> Result<(EmulatedRadio, Settings), Failure> {
    let emulated = switch_on()?;
    let new = read_memory(&emulated).await?;
    let mut channels = Channels::read(&new)?;
    let record = CatMemoryChannelRecord::from_channel(plain(146_520_000)?, false);
    channels.set(MemoryChannelAddress::Priority, &record)?;
    let mut prepared = new.clone();
    channels.store(&mut prepared)?;
    let prepared = write_memory(&emulated, &new.replacements(&prepared)?).await?;
    Ok((emulated, Settings::new(prepared)?))
}

/// The rounds of one test.
async fn check_share(share: usize) -> TestResult {
    let (emulated, mut settings) = prepared_radio().await?;
    let mut findings = Findings::default();
    for round in rounds_of(share) {
        settings = check_round(&emulated, &settings, round, &mut findings).await?;
    }
    findings.conclude()
}

/// The rounds are only planned here: what one of them leaves out, another has.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn no_value_is_left_out_of_all_rounds() -> TestResult {
    let (_emulated, prepared) = prepared_radio().await?;
    let mut tried: BTreeMap<(Setting, String), BTreeSet<Option<Profile>>> = BTreeMap::new();
    for share in 0..SHARES {
        let mut settings = prepared.clone();
        for round in rounds_of(share) {
            let (changes, plan) = plan(&settings, round)?;
            for change in changes {
                let key = (change.setting(), change.value().to_string());
                let _is_new = tried.entry(key).or_default().insert(change.profile());
            }
            settings = plan.after().clone();
        }
    }
    let mut findings = Findings::default();
    for setting in Setting::ALL.iter().copied() {
        let wanted = if setting.is_per_profile() {
            PROFILES_FOR_A_VALUE
        } else {
            1
        };
        for value in values(setting) {
            let value = setting.to(&value)?.value().to_string();
            let what = format!("{setting}: {value:?}");
            let count = tried.get(&(setting, value)).map_or(0, BTreeSet::len);
            findings.holds(count >= wanted, format!("{what} is tried {count} times"));
        }
    }
    findings.conclude()
}

/// A test for each share.
macro_rules! shares {
    ($($name:ident = $share:literal),+ $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            #[ignore = "requires a TM-D750 deck image"]
            async fn $name() -> TestResult {
                check_share($share).await
            }
        )+

        #[test]
        fn every_round_has_its_test() {
            assert_eq!([$($share),+], std::array::from_fn::<usize, SHARES, _>(|share| share));
        }
    };
}

shares! {
    every_setting_keeps_its_values_share_1 = 0,
    every_setting_keeps_its_values_share_2 = 1,
    every_setting_keeps_its_values_share_3 = 2,
    every_setting_keeps_its_values_share_4 = 3,
    every_setting_keeps_its_values_share_5 = 4,
    every_setting_keeps_its_values_share_6 = 5,
    every_setting_keeps_its_values_share_7 = 6,
    every_setting_keeps_its_values_share_8 = 7,
}
