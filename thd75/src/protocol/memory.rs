//! Answers to the channel commands `ME` and `MR`.
//!
//! The library does not write channels with `ME`: what the radio stores then
//! has not been checked. [`memory::channel_plan`](crate::memory::channel_plan)
//! writes them.

use crate::error::ProtocolError;
use crate::types::{Band, CatMemoryChannelRecord, CurrentMemorySelector, MemoryChannelAddress};

use super::Response;
use super::core::{CHANNEL_FIELD_COUNT, parse_channel_fields};
use super::fields::{boolean, decimal_u8, split_exact};

/// Reads an answer to one of these commands, `None` for any other.
pub(crate) fn parse_memory(
    mnemonic: &str,
    payload: &str,
) -> Option<Result<Response, ProtocolError>> {
    match mnemonic {
        "ME" => Some(parse_me(payload)),
        "MR" => Some(parse_mr(payload)),
        _ => None,
    }
}

/// Number of values in the answer to `ME`: the channel and its settings.
const ME_FIELD_COUNT: usize = 23;

/// `ME`: a channel with 22 settings.
///
/// | Value | Setting |
/// |---|---|
/// | 0 | the channel |
/// | 1 to 12 | receive frequency to reverse, as in `FO` |
/// | 13 | whether the channel has its own transmit frequency (odd split) |
/// | 14 | direction of the offset |
/// | 15 to 21 | tone to the code of the digital squelch, as in `FO` |
/// | 22 | scan lockout |
fn parse_me(payload: &str) -> Result<Response, ProtocolError> {
    let fields = split_exact::<ME_FIELD_COUNT>(payload, "ME")?;
    let selector = parse_memory_address(fields[0], "ME")?;

    // All settings but 13 and 22 also stand in `FO`, in this order.
    let fo_fields: [&str; CHANNEL_FIELD_COUNT] = [
        fields[1], fields[2], fields[3], fields[4], fields[5], fields[6], fields[7], fields[8],
        fields[9], fields[10], fields[11], fields[12], fields[14], fields[15], fields[16],
        fields[17], fields[18], fields[19], fields[20], fields[21],
    ];

    let channel = parse_channel_fields(&fo_fields, "ME")?;
    let split = boolean(fields[13], "ME", "split")?;
    let scan_lockout = boolean(fields[22], "ME", "scan_lockout")?;

    Ok(Response::MemoryChannel {
        selector,
        record: CatMemoryChannelRecord {
            channel,
            split,
            scan_lockout,
        },
    })
}

/// `MR`: `021`, `L00` or `Pri` for the recalled channel, `0,021` (with the
/// band) after a recall.
fn parse_mr(payload: &str) -> Result<Response, ProtocolError> {
    if payload.contains(',') {
        let [band_str, ch_str] = split_exact::<2>(payload, "MR")?;
        let band_val = decimal_u8(band_str, "MR", "band")?;

        let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
            command: "MR".to_owned(),
            field: "band".to_owned(),
            detail: e.to_string(),
        })?;

        let selector = parse_memory_address(ch_str, "MR")?;

        Ok(Response::MemoryRecallAck { band, selector })
    } else {
        let selector = parse_current_selector(payload)?;
        Ok(Response::CurrentChannel { selector })
    }
}

/// The address of a channel, such as `021` or `L00`.
fn parse_memory_address(
    payload: &str,
    command: &str,
) -> Result<MemoryChannelAddress, ProtocolError> {
    MemoryChannelAddress::try_from(payload).map_err(|error| ProtocolError::FieldParse {
        command: command.to_owned(),
        field: "memory_address".to_owned(),
        detail: error.to_string(),
    })
}

/// The recalled channel, which can also be `Pri`.
fn parse_current_selector(payload: &str) -> Result<CurrentMemorySelector, ProtocolError> {
    CurrentMemorySelector::try_from(payload).map_err(|error| ProtocolError::FieldParse {
        command: "MR".to_owned(),
        field: "current_selector".to_owned(),
        detail: error.to_string(),
    })
}
