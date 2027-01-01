//! What happens when messages between the computer and the radio are lost, or
//! the connection breaks.

use kenwood_tmd750::radio::readiness::SystemControlHost;

use crate::checks::{TestResult, losses};
use crate::support::{connected, on_a_radio_like_new, other_usb_port};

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

/// The computer sends the end of the session to the other port when this one
/// does not take it any more.
#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn a_break_costs_one_call() -> TestResult {
    if other_usb_port(&connected()?)?.is_none() {
        println!("nothing was tried: this needs another USB port of the radio");
        return Ok(());
    }
    on_a_radio_like_new("breaks", &[], async |like_new, findings| {
        let endpoint = like_new.tm_d750.endpoint().clone();
        let host = SystemControlHost::new();
        losses::a_break_costs_one_call(host, endpoint, &like_new.folder, findings).await
    })
    .await
}
