// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! The version reply, with the offsets that `MMDVMHost/Modem.cpp` uses.

use std::fmt;

use crate::capabilities::Capabilities;
use crate::error::MmdvmError;

/// The version of the protocol that a modem speaks.
///
/// It selects the layout of the version reply and of the status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProtocolVersion {
    /// Version 1. [`ModemStatus::parse_v1`](crate::ModemStatus::parse_v1) reads
    /// the status.
    V1,
    /// Version 2. [`ModemStatus::parse_v2`](crate::ModemStatus::parse_v2) reads
    /// the status.
    V2,
}

impl ProtocolVersion {
    /// Return 1 or 2.
    #[must_use]
    pub const fn get(self) -> u8 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
        }
    }
}

/// Reads the first byte of a version reply.
///
/// # Errors
///
/// Returns [`MmdvmError::UnsupportedProtocolVersion`] unless it is 1 or 2.
impl TryFrom<u8> for ProtocolVersion {
    type Error = MmdvmError;

    fn try_from(protocol: u8) -> Result<Self, Self::Error> {
        match protocol {
            1 => Ok(Self::V1),
            2 => Ok(Self::V2),
            _ => Err(MmdvmError::UnsupportedProtocolVersion { protocol }),
        }
    }
}

impl From<ProtocolVersion> for u8 {
    fn from(protocol: ProtocolVersion) -> Self {
        protocol.get()
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.get(), formatter)
    }
}

/// What a modem answers to
/// [`Command::GET_VERSION`](crate::Command::GET_VERSION).
///
/// | Byte of the payload | Version 1 | Version 2 |
/// | --- | --- | --- |
/// | 0 | 1 | 2 |
/// | 1 and 2 | description, up to the end | [`Capabilities`] |
/// | 3 | | type of the processor |
/// | 4 to 19 | | ID of the device |
/// | from 20 | | description, up to the end |
///
/// ```
/// use mmdvm_core::VersionResponse;
///
/// let mut payload = vec![2, 0x41, 0x01, 0];
/// payload.extend([0; 16]);
/// payload.extend(b"MMDVM 20240101\0");
///
/// let version = VersionResponse::parse(&payload)?;
/// assert_eq!(version.description(), "MMDVM 20240101");
/// let modes = version.capabilities().ok_or("version 1")?;
/// assert!(modes.has_dstar() && modes.has_fm() && modes.has_pocsag());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VersionResponse {
    protocol: ProtocolVersion,
    description: String,
    capabilities: Option<Capabilities>,
}

impl VersionResponse {
    /// Read the payload of a version reply.
    ///
    /// NULs and ASCII whitespace at the end of the description are removed. The
    /// description can be empty; whether that is enough to know the modem is up
    /// to the caller.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`MmdvmError::InvalidVersionResponse`] | no byte, or fewer than 20 with version 2 |
    /// | [`MmdvmError::UnsupportedProtocolVersion`] | neither version 1 nor 2 |
    /// | [`MmdvmError::InvalidVersionText`] | the description is not UTF-8 |
    /// | [`MmdvmError::VersionDescriptionControl`] | a control character within the description |
    pub fn parse(payload: &[u8]) -> Result<Self, MmdvmError> {
        let protocol = ProtocolVersion::try_from(
            payload
                .first()
                .copied()
                .ok_or(MmdvmError::InvalidVersionResponse)?,
        )?;
        let (offset, capabilities) = match protocol {
            ProtocolVersion::V1 => (1, None),
            ProtocolVersion::V2 => {
                let cap1 = payload
                    .get(1)
                    .copied()
                    .ok_or(MmdvmError::InvalidVersionResponse)?;
                let cap2 = payload
                    .get(2)
                    .copied()
                    .ok_or(MmdvmError::InvalidVersionResponse)?;
                (20, Some(Capabilities::from_bytes([cap1, cap2])))
            }
        };
        let raw = payload
            .get(offset..)
            .ok_or(MmdvmError::InvalidVersionResponse)?;
        let text = std::str::from_utf8(raw).map_err(|error| MmdvmError::InvalidVersionText {
            valid_up_to: error.valid_up_to(),
            error_len: error.error_len(),
        })?;
        let description = text.trim_end_matches(|character: char| {
            character == '\0' || character.is_ascii_whitespace()
        });
        if let Some((byte_offset, character)) = description
            .char_indices()
            .find(|(_, character)| character.is_control())
        {
            return Err(MmdvmError::VersionDescriptionControl {
                byte_offset,
                character,
            });
        }
        Ok(Self {
            protocol,
            description: description.to_owned(),
            capabilities,
        })
    }

    /// Return the version of the protocol.
    #[must_use]
    pub const fn protocol(&self) -> ProtocolVersion {
        self.protocol
    }

    /// Return the description, the name and version of the firmware.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Return the modes that the modem offers, or `None` with version 1, which
    /// does not send them.
    ///
    /// `MMDVMHost` assumes D-STAR, DMR, YSF, P25, NXDN and POCSAG then, but not
    /// FM.
    #[must_use]
    pub const fn capabilities(&self) -> Option<Capabilities> {
        self.capabilities
    }

    /// Return the description without a copy.
    #[must_use]
    pub fn into_description(self) -> String {
        self.description
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn v2_requires_every_fixed_header_byte_before_accepting_a_reply() -> TestResult {
        let mut payload = vec![2, 0x41, 1, 0];
        payload.extend_from_slice(&[0; 16]);
        payload.extend_from_slice(b"MMDVM test");
        for length in 0..20 {
            let result = VersionResponse::parse(payload.get(..length).ok_or("prefix")?);
            assert!(
                matches!(result, Err(MmdvmError::InvalidVersionResponse)),
                "length={length}: {result:?}"
            );
        }
        let parsed = VersionResponse::parse(&payload)?;
        assert_eq!(parsed.protocol(), ProtocolVersion::V2);
        assert_eq!(
            parsed
                .capabilities()
                .ok_or("missing capabilities")?
                .to_bytes(),
            [0x41, 1]
        );
        assert_eq!(parsed.description(), "MMDVM test");
        assert_eq!(
            VersionResponse::parse(payload.get(..20).ok_or("header")?)?.description(),
            ""
        );
        Ok(())
    }

    #[test]
    fn unknown_versions_and_invalid_description_bytes_are_rejected() -> TestResult {
        for protocol in [0, 3, u8::MAX] {
            let result = VersionResponse::parse(&[protocol, b'A']);
            assert!(
                matches!(result, Err(MmdvmError::UnsupportedProtocolVersion { protocol: actual }) if actual == protocol),
                "{result:?}"
            );
        }
        let invalid = VersionResponse::parse(&[1, b'A', 0xFF]);
        assert!(
            matches!(
                invalid,
                Err(MmdvmError::InvalidVersionText {
                    valid_up_to: 1,
                    error_len: Some(1)
                })
            ),
            "{invalid:?}"
        );
        let invalid = VersionResponse::parse(&[1, b'A', 0, b'B']);
        assert!(
            matches!(
                invalid,
                Err(MmdvmError::VersionDescriptionControl {
                    byte_offset: 1,
                    character: '\0'
                })
            ),
            "{invalid:?}"
        );
        let parsed = VersionResponse::parse(b"\x01MMDVM test\0 \t\0")?;
        assert_eq!(parsed.protocol(), ProtocolVersion::V1);
        assert_eq!(parsed.capabilities(), None);
        assert_eq!(parsed.description(), "MMDVM test");
        Ok(())
    }
}
