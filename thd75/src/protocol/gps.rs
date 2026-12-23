//! Answers to the GPS commands `GM`, `GP` and `GS`.

use crate::error::ProtocolError;
use crate::types::{GpsRadioMode, GpsSettings, NmeaSentences};

use super::Response;
use super::fields::{boolean, decimal_u8, split_exact};

/// Reads an answer to one of these commands, `None` for any other.
pub(crate) fn parse_gps(mnemonic: &str, payload: &str) -> Option<Result<Response, ProtocolError>> {
    match mnemonic {
        "GP" => Some(parse_gp(payload)),
        "GM" => Some(parse_gm(payload)),
        "GS" => Some(parse_gs(payload)),
        _ => None,
    }
}

/// `GP`: whether the receiver and its output are on, each 0 or 1.
fn parse_gp(payload: &str) -> Result<Response, ProtocolError> {
    let [gps_str, pc_str] = split_exact::<2>(payload, "GP")?;
    let gps_enabled = boolean(gps_str, "GP", "gps_enabled")?;
    let pc_output = boolean(pc_str, "GP", "pc_output")?;
    Ok(Response::GpsSettings {
        settings: GpsSettings::new()
            .with_enabled(gps_enabled)
            .with_pc_output(pc_output),
    })
}

/// `GM`: 0 for a transceiver, 1 for a GPS receiver.
fn parse_gm(payload: &str) -> Result<Response, ProtocolError> {
    let raw = decimal_u8(payload, "GM", "mode")?;
    let mode = GpsRadioMode::try_from(raw).map_err(|e| ProtocolError::FieldParse {
        command: "GM".into(),
        field: "mode".into(),
        detail: e.to_string(),
    })?;
    Ok(Response::GpsMode { mode })
}

/// `GS`: GGA, GLL, GSA, GSV, RMC and VTG, each 0 or 1. At least one is 1.
#[expect(
    clippy::similar_names,
    reason = "NMEA 0183 sentence type codes (gga/gll/gsa/gsv/rmc/vtg) are 3-char \
              identifiers fixed by the standard; several share character pairs by design \
              (gga ↔ gsa, gsv ↔ gga, etc.). Renaming would diverge from the wire-protocol \
              vocabulary the GS command speaks."
)]
fn parse_gs(payload: &str) -> Result<Response, ProtocolError> {
    let [raw_gga, raw_gll, raw_gsa, raw_gsv, raw_rmc, raw_vtg] = split_exact::<6>(payload, "GS")?;
    let sentences = NmeaSentences::try_from_flags([
        boolean(raw_gga, "GS", "gga")?,
        boolean(raw_gll, "GS", "gll")?,
        boolean(raw_gsa, "GS", "gsa")?,
        boolean(raw_gsv, "GS", "gsv")?,
        boolean(raw_rmc, "GS", "rmc")?,
        boolean(raw_vtg, "GS", "vtg")?,
    ])
    .map_err(|error| ProtocolError::FieldParse {
        command: "GS".to_owned(),
        field: "all".to_owned(),
        detail: error.to_string(),
    })?;
    Ok(Response::GpsSentences { sentences })
}
