//! Answers to `SD`.

use crate::error::ProtocolError;

use super::Response;
use super::fields::boolean;

/// Reads an answer to this command, `None` for any other.
pub(crate) fn parse_sd(mnemonic: &str, payload: &str) -> Option<Result<Response, ProtocolError>> {
    if mnemonic != "SD" {
        return None;
    }
    Some(boolean(payload, "SD", "value").map(|present| Response::SdCard { present }))
}
