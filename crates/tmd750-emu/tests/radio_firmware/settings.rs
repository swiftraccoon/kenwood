//! Every setting in every profile, with the rounds of [`rounds`].

use std::collections::{BTreeMap, BTreeSet};

use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{CatMemoryChannelRecord, MemoryChannelAddress};
use kenwood_tmd750::{Channels, Market, Profile, Setting};
use tmd750_emu::radio::{EmulatedRadio, Port};

use crate::checks::records::plain;
use crate::checks::rounds::{self, PROFILES_FOR_A_VALUE, is_held};
use crate::checks::values::values;
use crate::support::{
    Failure, Findings, TestResult, connect, read_memory, switch_on, write_memory,
};

/// The tests share the rounds out, and run at the same time.
const SHARES: usize = 8;

/// The rounds of a share.
fn rounds_of(share: usize) -> impl Iterator<Item = usize> {
    (share..rounds::rounds()).step_by(SHARES)
}

/// One round on a radio, which holds `before`. Returns what it holds after.
async fn check_round(
    emulated: &EmulatedRadio,
    before: &Settings,
    round: usize,
    findings: &mut Findings,
) -> Result<Settings, Failure> {
    let changes = rounds::changes(round)?;
    let (changes, plan) = rounds::plan(before, changes, Interface::PanelUsb)?;
    let after = write_memory(emulated, plan.guarded_replacements()).await?;
    let after = Settings::new(after)?;
    rounds::compare(round, &changes, &plan, &after, findings);
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    rounds::compare_commands(&mut radio, round, &after, findings).await;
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
pub(crate) async fn prepared_radio() -> Result<(EmulatedRadio, Settings), Failure> {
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
            let changes = rounds::changes(round)?;
            let (changes, plan) = rounds::plan(&settings, changes, Interface::PanelUsb)?;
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
