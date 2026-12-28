//! The one test that transmits.

use std::time::Duration;

use kenwood_tmd750::types::{Band, Frequency, PowerLevel, SelectableMode, Tuning};
use kenwood_tmd750::{Error, Setting};

use crate::checks::TestResult;
use crate::checks::tasks::prepare;
use crate::support::on_a_radio_like_new;

/// How long the radio transmits.
const SHORT: Duration = Duration::from_millis(300);

/// Transmit for [`SHORT`] in FM, with low power, on the frequency that
/// `TMD750_TRANSMIT` names in MHz. Nobody else may use it, and the operator has
/// to be allowed to.
#[tokio::test]
#[ignore = "transmits with a connected TM-D750 when TMD750_TRANSMIT names a frequency"]
async fn a_short_transmission_begins_and_ends() -> TestResult {
    let Ok(frequency) = std::env::var("TMD750_TRANSMIT") else {
        println!("nothing was transmitted, because TMD750_TRANSMIT is not set");
        return Ok(());
    };
    let tuning = Tuning::new(Frequency::from_mhz_str(&frequency)?, SelectableMode::Fm);
    on_a_radio_like_new("transmitting", &[], async |like_new, findings| {
        let mut radio = like_new.tm_d750.connect().await?;
        prepare(&mut radio).await?;
        let _record = radio.tune(Band::A, &tuning).await?;
        radio.set_power_level(Band::A, PowerLevel::Low).await?;
        let inhibited = radio.transmit_for(Band::A, SHORT).await;
        findings.refused("with TX Inhibit on", inhibited);
        radio.close().await?;

        let file = like_new.folder.join("inhibited.d750");
        let off = Setting::TxInhibit.to("Off")?.allow_transmit();
        let _report = like_new.tm_d750.change_settings(file, [off]).await?;
        let mut radio = like_new.tm_d750.connect().await?;
        let on_band_b = radio.transmit_for(Band::B, SHORT).await;
        findings.holds(
            matches!(on_band_b, Err(Error::NotPttBand { .. })),
            format!("on a band without PTT: {on_band_b:?}"),
        );
        if radio.get_busy(Band::A).await? {
            return Err("somebody uses the frequency".into());
        }
        let sent = radio.transmit_for(Band::A, SHORT).await;
        let _done = findings.value("a short transmission", sent);
        let busy = radio.get_busy(Band::A).await;
        findings.equal("the radio receives again", busy, &false);
        radio.close().await?;
        Ok(())
    })
    .await
}
