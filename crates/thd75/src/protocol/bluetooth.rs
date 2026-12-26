//! Answers to `BT`.

use crate::error::ProtocolError;

use super::Response;
use super::fields::boolean;

/// Reads an answer to this command, `None` for any other.
pub(crate) fn parse_bluetooth(
    mnemonic: &str,
    payload: &str,
) -> Option<Result<Response, ProtocolError>> {
    if mnemonic != "BT" {
        return None;
    }
    Some(parse_bt(payload))
}

/// `BT`: 0 or 1.
fn parse_bt(payload: &str) -> Result<Response, ProtocolError> {
    boolean(payload, "BT", "enabled").map(|enabled| Response::Bluetooth { enabled })
}
