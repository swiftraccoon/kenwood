//! Answers to `TN`, `DC` and `RT`.

use crate::error::ProtocolError;
use crate::types::radio_params::TncMode;
use crate::types::{DstarCallsign, DstarMemo, DstarSlot, RadioClock, TncDataBand};

use super::Response;
use super::fields::{decimal_u8, split_exact};

/// Reads an answer to one of these commands, `None` for any other.
pub(crate) fn parse_tone(mnemonic: &str, payload: &str) -> Option<Result<Response, ProtocolError>> {
    match mnemonic {
        "TN" => Some(parse_tn(payload)),
        "DC" => Some(parse_dc(payload)),
        "RT" => Some(parse_rt(payload)),
        _ => None,
    }
}

/// `TN`: mode and band of the TNC, such as `0,0`.
fn parse_tn(payload: &str) -> Result<Response, ProtocolError> {
    let [mode_str, data_band_str] = split_exact::<2>(payload, "TN")?;
    let mode_raw = decimal_u8(mode_str, "TN", "mode")?;
    let mode = TncMode::try_from(mode_raw).map_err(|e| ProtocolError::FieldParse {
        command: "TN".to_owned(),
        field: "mode".to_owned(),
        detail: e.to_string(),
    })?;
    let data_band_raw = decimal_u8(data_band_str, "TN", "data band")?;
    let data_band =
        TncDataBand::try_from(data_band_raw).map_err(|e| ProtocolError::FieldParse {
            command: "TN".to_owned(),
            field: "data band".to_owned(),
            detail: e.to_string(),
        })?;
    Ok(Response::TncMode { mode, data_band })
}

/// `DC`: slot, callsign and memo with spaces at their end, such as
/// `1,N0CALL  ,D75A`, or `3,,` for an empty slot.
fn parse_dc(payload: &str) -> Result<Response, ProtocolError> {
    let [slot_str, callsign_str, memo_str] = split_exact::<3>(payload, "DC")?;
    let raw_slot = decimal_u8(slot_str, "DC", "slot")?;
    let slot = DstarSlot::new(raw_slot).map_err(|e| ProtocolError::FieldParse {
        command: "DC".into(),
        field: "slot".into(),
        detail: e.to_string(),
    })?;
    let callsign = DstarCallsign::new(callsign_str).map_err(|error| ProtocolError::FieldParse {
        command: "DC".to_owned(),
        field: "callsign".to_owned(),
        detail: error.to_string(),
    })?;
    let memo = DstarMemo::new(memo_str).map_err(|error| ProtocolError::FieldParse {
        command: "DC".to_owned(),
        field: "memo".to_owned(),
        detail: error.to_string(),
    })?;
    Ok(Response::DstarCallsign {
        slot,
        callsign,
        memo,
    })
}

/// `RT`: `YYMMDDHHmmss`, such as `240104095700`, or twelve hyphens if the clock
/// is not set.
fn parse_rt(payload: &str) -> Result<Response, ProtocolError> {
    let clock = RadioClock::try_from(payload).map_err(|error| ProtocolError::FieldParse {
        command: "RT".to_owned(),
        field: "clock".to_owned(),
        detail: error.to_string(),
    })?;
    Ok(Response::RealTimeClock { clock })
}
