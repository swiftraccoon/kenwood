// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The two CAT commands that tell which radio is connected.
//!
//! `ID` asks for the model and `FV` for the firmware version. Lodestar compares
//! both with [`mcp_d75_schema_target`](crate::mcp_d75_schema_target) before it
//! changes a setting of the radio.
//!
//! ```
//! use lodestar_core::{CatCommand, CatResponse, encode_cat, parse_cat_line};
//!
//! assert_eq!(encode_cat(CatCommand::Identify), b"ID\r");
//! assert_eq!(
//!     parse_cat_line(b"ID TH-D75\r".to_vec()),
//!     CatResponse::Identify { model: "TH-D75".to_owned() }
//! );
//! ```

/// A question to the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatCommand {
    /// Ask for the model, with `ID`.
    Identify,
    /// Ask for the firmware version, with `FV`.
    FirmwareVersion,
}

/// What the radio answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatResponse {
    /// The model.
    Identify {
        /// Name of the model, such as `TH-D75`.
        model: String,
    },
    /// The firmware version.
    FirmwareVersion {
        /// The version, such as `1.03`.
        version: String,
    },
    /// `?`: the radio refuses the command.
    Unknown,
    /// `N`: the radio cannot do this in its present state.
    NotAvailableInMode,
    /// Any other line.
    Raw {
        /// The line without the spaces around it. Bytes that are not UTF-8 are
        /// U+FFFD in it.
        line: String,
    },
}

/// Return the bytes that ask the radio, with the carriage return at the end.
#[must_use]
pub fn encode_cat(command: CatCommand) -> Vec<u8> {
    match command {
        CatCommand::Identify => b"ID\r".to_vec(),
        CatCommand::FirmwareVersion => b"FV\r".to_vec(),
    }
}

/// Read one line from the radio, with or without its carriage return.
///
/// Spaces around the line do not count.
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI passes bytes as an owned vector"
)]
pub fn parse_cat_line(line: Vec<u8>) -> CatResponse {
    let text = String::from_utf8_lossy(&line);
    let text = text.trim();
    if let Some(model) = text.strip_prefix("ID ") {
        return CatResponse::Identify {
            model: model.trim().to_owned(),
        };
    }
    if let Some(version) = text.strip_prefix("FV ") {
        return CatResponse::FirmwareVersion {
            version: version.trim().to_owned(),
        };
    }
    match text {
        "?" => CatResponse::Unknown,
        "N" => CatResponse::NotAvailableInMode,
        _ => CatResponse::Raw {
            line: text.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{CatResponse, parse_cat_line};

    // The queries and the answers of the radio are compared with
    // `kenwood-thd75` in `crate::thd75_agreement`.

    #[test]
    fn parse_unknown_shape_is_raw() {
        assert_eq!(
            parse_cat_line(b"WEIRD STUFF".to_vec()),
            CatResponse::Raw {
                line: "WEIRD STUFF".to_owned(),
            },
        );
    }

    #[test]
    fn parse_strips_leading_trailing_whitespace() {
        let r = parse_cat_line(b"  ID TH-D75\r\n".to_vec());
        assert_eq!(
            r,
            CatResponse::Identify {
                model: "TH-D75".to_owned(),
            },
        );
    }
}
