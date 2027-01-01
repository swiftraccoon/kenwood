//! The one test that transmits.

use std::time::Duration;

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::types::{Band, Frequency, PowerLevel, SelectableMode, Tuning};
use kenwood_tmd750::{Error, Radio, Setting};
use kenwood_transport::Transport;
use tokio::time::{Instant, sleep, timeout};

use crate::checks::TestResult;
use crate::checks::tasks::prepare;
use crate::support::on_a_radio_like_new;

/// How long the radio transmits. The answers to `TX` and `RX` come on top of
/// this, and all of it is to take 0.3 seconds at most.
const SHORT: Duration = Duration::from_millis(250);

/// How long a second request may take meanwhile, for the same reason.
const SECOND_REQUEST: Duration = Duration::from_millis(200);

/// How long nobody may be heard before the radio transmits.
const CLEAR: Duration = Duration::from_secs(2);

/// Tune band A, and give it low power.
async fn tune<T: Transport>(radio: &mut Radio<T>, tuning: &Tuning) -> TestResult {
    let _record = radio.tune(Band::A, tuning).await?;
    radio.set_power_level(Band::A, PowerLevel::Low).await?;
    Ok(())
}

/// Transmit for [`SHORT`] in FM, with low power, on the frequency that
/// `TMD750_TRANSMIT` names in MHz. Over USB, transmit once more until a second
/// request is refused, which takes less time. Nobody else may use the
/// frequency, and the operator has to be allowed to.
///
/// If the connection breaks meanwhile, the time-out timer ends the transmission
/// after half a minute. The next connection, which puts the radio back, ends it
/// before that.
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
        tune(&mut radio, &tuning).await?;
        let inhibited = radio.transmit_for(Band::A, SHORT).await;
        findings.refused("with TX Inhibit on", inhibited);
        radio.close().await?;

        let file = like_new.folder.join("inhibited.d750");
        let changes = [
            Setting::TimeOutTimer.to("0.5 min")?,
            Setting::TxInhibit.to("Off")?.allow_transmit(),
        ];
        let _report = like_new.tm_d750.change_settings(file, changes).await?;
        let mut radio = like_new.tm_d750.connect().await?;
        // Somebody can have turned the dial meanwhile.
        tune(&mut radio, &tuning).await?;
        let begun = Instant::now();
        while begun.elapsed() < CLEAR {
            if radio.get_busy(Band::A).await? {
                return Err("somebody uses the frequency".into());
            }
            sleep(Duration::from_millis(100)).await;
        }

        let sent = radio.transmit_for(Band::A, SHORT).await;
        let _done = findings.value("a short transmission", sent);
        if radio.get_busy(Band::A).await? {
            return Err("the radio does not receive again, or somebody transmits".into());
        }
        if like_new.tm_d750.endpoint().uses_bluetooth() {
            println!("  A second request was not tried: it takes too long over Bluetooth");
            radio.close().await?;
            return Ok(());
        }

        // The refusal of the second request also ends the transmission. This does so
        // too, when that takes longer than expected.
        radio.transmit(Band::A).await?;
        let again = timeout(SECOND_REQUEST, radio.transmit(Band::A)).await;
        let ended = radio.receive().await;
        let _done = findings.value("the end", ended);
        match again {
            Ok(again) => findings.holds(
                matches!(
                    again,
                    Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
                ),
                format!("while the radio transmits: {again:?}"),
            ),
            Err(_elapsed) => println!("  The refusal of a second request took too long"),
        }
        let busy = radio.get_busy(Band::A).await;
        findings.equal("the radio receives after that, too", busy, &false);
        radio.close().await?;
        Ok(())
    })
    .await
}
