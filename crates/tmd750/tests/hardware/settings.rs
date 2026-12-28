//! The settings, written in programming mode.

use kenwood_tmd750::{Change, Profile, Setting};

use crate::checks::TestResult;
use crate::checks::rounds::{changes, compare, compare_commands, plan, rounds};
use crate::checks::tasks::interface;
use crate::support::on_a_radio_like_new;

/// How many of the [`rounds`] the radio gets. It starts again twice in each.
const ROUNDS: usize = 8;

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_profile_keeps_its_settings() -> TestResult {
    on_a_radio_like_new("settings", &[], async |like_new, findings| {
        let interface = interface(&like_new.tm_d750)?;
        let mut settings = like_new.tm_d750.read_settings().await?;
        for round in (0..ROUNDS).map(|number| number * rounds() / ROUNDS) {
            println!("  round {round}");
            let mut changes = changes(round)?;
            changes.retain(|change| is_tried(change, settings.active_profile()));
            let (changes, plan) = plan(&settings, changes, interface)?;
            let file = like_new.folder.join(format!("round {round}.d750"));
            let _report = like_new
                .tm_d750
                .change_settings(file, changes.clone())
                .await?;
            let after = like_new.tm_d750.read_settings().await?;
            compare(round, &changes, &plan, &after, findings);
            let mut radio = like_new.tm_d750.connect().await?;
            compare_commands(&mut radio, round, &after, findings).await;
            radio.close().await?;
            settings = after;
        }
        Ok(())
    })
    .await
}

/// Whether the radio stays as it is in use: silent, in its profile, and
/// connected. A profile that is not in use can have every value.
fn is_tried(change: &Change, in_use: Profile) -> bool {
    let keeps_the_radio = !matches!(
        change.setting(),
        Setting::ActiveProfile
            | Setting::DvGatewayMode
            | Setting::TxInhibit
            | Setting::UsbFunction
            | Setting::Wlan
    );
    let is_in_use = change.profile().is_none_or(|profile| profile == in_use);
    let acts = change.effect().is_some()
        || matches!(
            change.setting(),
            Setting::PmAutoStore | Setting::VoiceGuidance
        );
    keeps_the_radio && !(is_in_use && acts)
}
