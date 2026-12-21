//! Every setting in every profile: the library writes it in programming mode,
//! the firmware keeps it, and the commands report it.
//!
//! A round gives every setting one of its values and every profile another
//! one. After all rounds each setting has had all the values that
//! [`values`] lists for it, except where a value does not go together with
//! the others of its round.

use kenwood_tmd750::settings::{PlanError, Settings, Value};
use kenwood_tmd750::{Change, Profile, Setting, UsbRadio};
use tmd750_emu::radio::EmulatedHost;

use crate::support::{Failure, Findings, TestResult, switch_on, usb_radio};
use crate::values::values;

/// The tests share the rounds out, and run at the same time.
const SHARES: usize = 8;

/// How many rounds it takes until every setting has had all its values.
fn rounds() -> usize {
    Setting::ALL
        .iter()
        .map(|setting| {
            let count = values(*setting).len();
            if setting.is_per_profile() {
                count.div_ceil(Profile::ALL.len())
            } else {
                count
            }
        })
        .max()
        .unwrap_or(0)
}

/// The changes of a round.
fn changes(round: usize) -> Result<Vec<Change>, Failure> {
    let mut changes = Vec::new();
    for setting in Setting::ALL.iter().copied() {
        // While the gateway is on, nothing can be written any more.
        if setting == Setting::DvGatewayMode {
            continue;
        }
        let values = values(setting);
        let change = |number| -> Result<Change, Failure> {
            let value = values.iter().cycle().nth(number).ok_or("nothing to try")?;
            Ok(setting.to(value)?.allow_transmit().allow_disconnect())
        };
        if setting.is_per_profile() {
            for (number, profile) in (round * Profile::ALL.len()..).zip(Profile::ALL) {
                changes.push(change(number)?.in_profile(profile));
            }
        } else {
            changes.push(change(round)?);
        }
    }
    Ok(changes)
}

/// The profile that is in use after the changes.
fn profile_in_use(settings: &Settings, changes: &[Change]) -> Profile {
    changes
        .iter()
        .find(|change| change.setting() == Setting::ActiveProfile)
        .and_then(|change| change.value().as_str().parse().ok())
        .unwrap_or_else(|| settings.active_profile())
}

/// Leave out the changes that do not go together with the others.
fn fitting(settings: &Settings, mut changes: Vec<Change>) -> Result<Vec<Change>, Failure> {
    loop {
        let count = changes.len();
        match settings.plan(changes.clone()) {
            Ok(_plan) => return Ok(changes),
            Err(PlanError::Rule {
                setting, profile, ..
            }) => {
                let profile = profile.unwrap_or_else(|| profile_in_use(settings, &changes));
                changes.retain(|change| {
                    change.setting() != setting
                        || change.profile().is_some_and(|other| other != profile)
                });
            }
            Err(PlanError::Units { setting, .. }) => {
                changes.retain(|change| change.setting() != setting);
            }
            Err(error) => return Err(error.into()),
        }
        if changes.len() == count {
            return Err("a rule speaks of no change".into());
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

/// One round on a radio.
async fn check_round(
    radio: &mut UsbRadio<EmulatedHost>,
    backup: &std::path::Path,
    round: usize,
    findings: &mut Findings,
) -> TestResult {
    let before = radio.read_settings().await?;
    let changes = fitting(&before, changes(round)?)?;
    let _report = radio.change_settings(backup, changes.clone()).await?;
    let after = radio.read_settings().await?;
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
    for difference in before.differences(&after) {
        let is_wanted = changes
            .iter()
            .any(|change| change.setting() == difference.setting());
        findings.holds(is_wanted, format!("round {round}, by itself: {difference}"));
    }
    let mut radio = radio.connect().await?;
    for setting in Setting::ALL.iter().copied() {
        if setting.has_command() {
            let what = format!("round {round}, {setting} by command");
            findings.equal(what, radio.get_setting(setting).await, &after.get(setting));
        }
    }
    Ok(())
}

/// The rounds of one test.
async fn check_share(share: usize) -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = usb_radio(&emulated).await?;
    let mut findings = Findings::default();
    for round in (share..rounds()).step_by(SHARES) {
        let backup = files.path().join(format!("{round}.d750"));
        check_round(&mut radio, &backup, round, &mut findings).await?;
    }
    findings.conclude()
}

/// A test for each share.
macro_rules! shares {
    ($($name:ident = $share:literal),+ $(,)?) => {
        $(
            #[tokio::test(start_paused = true)]
            #[ignore = "requires TMD750_V102_RELEASE"]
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
