//! What a station has to know before it starts.

use std::fmt;
use std::str::FromStr;

use dstar_gateway_core::hosts::HostDirectory;
use dstar_gateway_core::{Callsign, RoutingCallsign};

/// The callsign of your station.
///
/// It has 1 to 7 letters and digits, and no module. Small letters become
/// capitals.
///
/// ```
/// use dstar_station::StationCallsign;
///
/// let callsign: StationCallsign = "n0call".parse()?;
/// assert_eq!(callsign.to_string(), "N0CALL");
/// assert!("N0CALL C".parse::<StationCallsign>().is_err());
/// # Ok::<(), dstar_station::StationCallsignError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StationCallsign(RoutingCallsign);

/// Why a text is no [`StationCallsign`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a callsign has 1 to 7 letters and digits, such as N0CALL")]
pub struct StationCallsignError;

impl FromStr for StationCallsign {
    type Err = StationCallsignError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if !text.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(StationCallsignError);
        }
        let callsign = text.to_ascii_uppercase().parse();
        callsign
            .map(Self)
            .map_err(|_too_long_or_empty| StationCallsignError)
    }
}

impl fmt::Display for StationCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl From<StationCallsign> for RoutingCallsign {
    fn from(callsign: StationCallsign) -> Self {
        callsign.0
    }
}

/// Fills the eighth place with a space.
impl From<StationCallsign> for Callsign {
    fn from(callsign: StationCallsign) -> Self {
        callsign.0.into()
    }
}

/// The settings of a [`DstarStation`](crate::DstarStation).
///
/// ```
/// use dstar_station::StationConfig;
///
/// let config = StationConfig {
///     echo: false,
///     ..StationConfig::new("N0CALL".parse()?)
/// };
/// # drop(config);
/// # Ok::<(), dstar_station::StationCallsignError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationConfig {
    /// Your callsign, with which the station links.
    ///
    /// The calls of the radio carry the callsign that is set at the radio.
    pub callsign: StationCallsign,
    /// Whether the station repeats a call to `E` (seven spaces and the letter) to
    /// the radio, up to 60 seconds of it.
    ///
    /// This is for [`DstarStation::attach`](crate::DstarStation::attach). A modem
    /// of your own has its own setting.
    pub echo: bool,
    /// Where reflectors are, for links that name no address.
    ///
    /// REF reflectors do not have to be here.
    /// [`parse_hosts_file`](dstar_gateway_core::hosts::parse_hosts_file) reads a
    /// list.
    pub hosts: HostDirectory,
}

impl StationConfig {
    /// A station with the echo and with no addresses of its own.
    #[must_use]
    pub const fn new(callsign: StationCallsign) -> Self {
        Self {
            callsign,
            echo: true,
            hosts: HostDirectory::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_callsign_is_read_in_any_letter_case() -> Result<(), StationCallsignError> {
        for (text, callsign) in [("n0call", "N0CALL"), ("ABCDEF7", "ABCDEF7"), ("a", "A")] {
            assert_eq!(text.parse::<StationCallsign>()?.to_string(), callsign);
        }
        Ok(())
    }

    #[test]
    fn other_texts_are_no_callsign() {
        for text in [
            "",
            "INVALIDCALLSIGN",
            "ABCDEFGH",
            "N0CALL C",
            "N0-CALL",
            "\u{c9}",
        ] {
            let read = text.parse::<StationCallsign>();
            assert_eq!(read, Err(StationCallsignError), "{text:?}");
        }
    }
}
