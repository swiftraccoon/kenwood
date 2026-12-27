//! What happens when messages between the computer and the radio are lost.

use kenwood_tmd750::radio::readiness::SystemControlHost;

use crate::checks::{TestResult, losses};
use crate::support::on_a_radio_like_new;

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn a_session_survives_losses() -> TestResult {
    on_a_radio_like_new("losses", &[], async |like_new, findings| {
        let endpoint = like_new.tm_d750.endpoint().clone();
        let mut host = SystemControlHost::new();
        losses::a_session_survives_losses(&mut host, &endpoint, findings).await
    })
    .await
}
