//! A radio that is asked whether WLAN is on, for the tests of each workflow
//! that gives up if it is.

use kenwood_tmd750::protocol::mcp::regions::menu_regions;
use kenwood_tmd750::protocol::mcp::{ACK, Header};
use kenwood_tmd750::types::Region;
use kenwood_transport::MockTransport;

/// Where the memory holds its layout and the profile in use.
const LAYOUT: u32 = 10;
const PROFILE_IN_USE: u32 = 0x4_F009;
/// Where it holds WLAN of the six profiles.
const WLAN: [u32; 6] = [0x5_144C, 0x5_344C, 0x5_544C, 0x5_744C, 0x5_944C, 0x5_B44C];

/// Expect the pages that say whether WLAN is on, from a radio that uses PM1. It
/// is on in PM Off, and in PM1 if `is_on`.
pub(crate) fn looks_for_wlan(mock: &mut MockTransport, is_on: bool) {
    let [pm_off, pm1, ..] = WLAN;
    let stored = |address| match address {
        PROFILE_IN_USE => 1,
        _ if address == pm_off => 1,
        _ if address == pm1 => u8::from(is_on),
        _ => 0,
    };
    for page in menu_regions().into_iter().flat_map(Region::pages) {
        let region = page.region();
        let addresses = region.start()..region.end();
        let is_asked_for = [LAYOUT, PROFILE_IN_USE]
            .iter()
            .chain(&WLAN)
            .any(|address| addresses.contains(address));
        if is_asked_for {
            let mut answer = Header::write_request(page).to_vec();
            answer.extend(addresses.map(stored));
            mock.expect(&Header::read_request(page), &answer);
            mock.expect(&[ACK], &[ACK]);
        }
    }
}
