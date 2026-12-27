//! Tests of whether the radio has a callsign to transmit with.

use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};
use kenwood_tmd750::{Change, Identity, Setting, Settings};

use super::TestResult;
use crate::dstar::session::has_no_callsign;

/// The settings of a radio that has no callsign, after these changes.
fn settings(
    changes: impl IntoIterator<Item = Change>,
) -> Result<Settings, Box<dyn std::error::Error>> {
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.03")?,
        radio_type: RadioType::new("K,2,1")?,
    };
    let layout = D750Layout::Radio;
    let header = D750Header::new(layout, &identity)?;
    let file = D750File::new(header, vec![0; layout.image_size()])?;
    let settings = Settings::from_d750(&file.to_bytes())?;
    Ok(settings.plan(changes)?.after().clone())
}

#[test]
fn the_callsign_that_menu_651_selects_is_looked_at() -> TestResult {
    assert!(has_no_callsign(&settings([])?), "there is none");
    let own = [
        Setting::DvGatewayMyCallsign1,
        Setting::DvGatewayMyCallsign2,
        Setting::DvGatewayMyCallsign3,
        Setting::DvGatewayMyCallsign4,
        Setting::DvGatewayMyCallsign5,
        Setting::DvGatewayMyCallsign6,
    ];
    for (number, own) in (1..).zip(own) {
        let select = Setting::DvGatewayMyCallsign.to(format!("Callsign {number}"))?;
        let callsign = own.to("N0CALL B")?;
        let empty = settings([select.clone()])?;
        assert!(has_no_callsign(&empty), "{own} is empty");
        let stored = settings([select, callsign.clone()])?;
        assert!(!has_no_callsign(&stored), "{own} is stored");
        let other = Setting::DvGatewayMyCallsign.to(format!("Callsign {}", number % 6 + 1))?;
        let other = settings([other, callsign])?;
        assert!(has_no_callsign(&other), "{own} is not the selected one");
    }
    Ok(())
}
