//! Answers to `SF` and `BS`.

use crate::error::ProtocolError;
use crate::types::mode::StepSize;
use crate::types::{AntennaInput, Band};

use super::Response;
use super::fields::{boolean, fixed_decimal_u8, split_exact, upper_hex_nibble};

/// Reads an answer to one of these commands, `None` for any other.
pub(crate) fn parse_scan(mnemonic: &str, payload: &str) -> Option<Result<Response, ProtocolError>> {
    match mnemonic {
        "SF" => Some(parse_sf(payload)),
        "BS" => Some(parse_bs(payload)),
        _ => None,
    }
}

/// `SF`: band and tuning step, `0` to `B`.
fn parse_sf(payload: &str) -> Result<Response, ProtocolError> {
    let [band_str, step_str] = split_exact::<2>(payload, "SF")?;
    let band_val = fixed_decimal_u8::<1>(band_str, "SF", "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: "SF".to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;
    let step_val = upper_hex_nibble(step_str, "SF", "step")?;
    let step = StepSize::try_from(step_val).map_err(|e| ProtocolError::FieldParse {
        command: "SF".to_owned(),
        field: "step".to_owned(),
        detail: e.to_string(),
    })?;
    Ok(Response::StepSize { band, step })
}

/// `BS`: 0 for the antenna connector, 1 for the bar antenna inside.
fn parse_bs(payload: &str) -> Result<Response, ProtocolError> {
    boolean(payload, "BS", "internal bar selection").map(|internal_bar| Response::AntennaInput {
        input: if internal_bar {
            AntennaInput::InternalBar
        } else {
            AntennaInput::Connector
        },
    })
}
