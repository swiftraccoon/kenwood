// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Remembered connection targets, checked before they are saved or used.

use std::error::Error;
use std::fmt;
use std::str::FromStr;

use dstar_gateway_core::hosts::{HostEndpoint, HostEntry};
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign, TypeError};

/// Separates the fields of a saved target.
const DELIMITER: char = '|';

/// A reflector that the operator marked or used, with the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedHost {
    callsign: RoutingCallsign,
    endpoint: HostEndpoint,
    protocol: ProtocolKind,
    module: Module,
}

impl SavedHost {
    /// Remembers a target that a [`ConnectConfig`](crate::session::ConnectConfig)
    /// accepts and that the settings file can hold.
    pub(crate) fn new(
        callsign: RoutingCallsign,
        endpoint: HostEndpoint,
        protocol: ProtocolKind,
        module: Module,
    ) -> Result<Self, SavedHostError> {
        if callsign.to_string().contains(DELIMITER) {
            return Err(SavedHostError::Delimiter);
        }
        let _dcs_name_checked =
            ClientProtocol::for_reflector(protocol, callsign).map_err(SavedHostError::Identity)?;
        Ok(Self {
            callsign,
            endpoint,
            protocol,
            module,
        })
    }

    pub(crate) const fn callsign(&self) -> RoutingCallsign {
        self.callsign
    }
    pub(crate) const fn endpoint(&self) -> &HostEndpoint {
        &self.endpoint
    }
    pub(crate) const fn protocol(&self) -> ProtocolKind {
        self.protocol
    }
    pub(crate) const fn module(&self) -> Module {
        self.module
    }

    /// Whether this is the reflector of a directory entry. Name and protocol
    /// tell, as in the directory; the address may have changed since.
    pub(crate) fn is_entry(&self, entry: &HostEntry) -> bool {
        self.protocol == entry.protocol
            && self
                .callsign
                .to_string()
                .eq_ignore_ascii_case(entry.name.as_str())
    }
}

/// The form of a target in the settings file:
/// `callsign|host|port|protocol|module`.
impl fmt::Display for SavedHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            callsign,
            endpoint: HostEndpoint { address, port },
            protocol,
            module,
        } = self;
        write!(f, "{callsign}|{address}|{port}|{protocol}|{module}")
    }
}

impl FromStr for SavedHost {
    type Err = SavedHostError;

    fn from_str(text: &str) -> Result<Self, SavedHostError> {
        let fields: Vec<&str> = text.split(DELIMITER).collect();
        let [callsign, host, port, protocol, module] = *fields.as_slice() else {
            return Err(SavedHostError::Text);
        };
        let (Ok(callsign), Ok(endpoint), Ok(protocol), Ok(module)) = (
            callsign.parse(),
            HostEndpoint::from_parts(host, port),
            protocol.parse(),
            module.parse(),
        ) else {
            return Err(SavedHostError::Text);
        };
        Self::new(callsign, endpoint, protocol, module)
    }
}

/// A target that cannot be remembered.
#[derive(Debug)]
pub(crate) enum SavedHostError {
    /// The text does not have the five fields of a target.
    Text,
    /// The name contains the character that separates the saved fields.
    Delimiter,
    /// The protocol does not accept this reflector name.
    Identity(TypeError),
}

impl fmt::Display for SavedHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text => f.write_str("expected callsign|host|port|protocol|module"),
            Self::Delimiter => write!(f, "a saved reflector name cannot contain {DELIMITER}"),
            Self::Identity(error) => write!(f, "saved reflector: {error}"),
        }
    }
}

impl Error for SavedHostError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Identity(error) => Some(error),
            Self::Text | Self::Delimiter => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn a_target_reads_back_as_written() -> TestResult {
        for text in [
            "REF030|::1|20001|DPlus|C",
            "XRF757|xrf757.example|30001|DExtra|A",
            "DCS001|192.0.2.1|30051|DCS|Z",
        ] {
            assert_eq!(text.parse::<SavedHost>()?.to_string(), text, "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_target_with_a_wrong_field_is_refused() {
        for invalid in [
            "REF030|bad|host|20001|DPlus|C",
            "REF030|host.example|20001|DPlus",
            "REF030|host.example|0|DPlus|C",
            "REF030|https://example.org|20001|DPlus|C",
            "REF030|host.example|20001|DPlus|CC",
            "REF030|host.example|20001|unknown|C",
            "POLARIS|host.example|30051|DCS|C",
            "REF030|host.example|20001|DPlus|!",
        ] {
            assert!(invalid.parse::<SavedHost>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_name_that_the_file_cannot_hold_is_refused() -> TestResult {
        let host = SavedHost::new(
            "A|B".parse()?,
            HostEndpoint::from_parts("host.example", "20001")?,
            ProtocolKind::DPlus,
            Module::C,
        );
        assert!(matches!(host, Err(SavedHostError::Delimiter)), "{host:?}");
        Ok(())
    }
}
