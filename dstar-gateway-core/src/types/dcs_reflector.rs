//! The names of `DCS` reflectors.

use std::fmt;
use std::str::FromStr;

use super::{Callsign, RoutingCallsign, TypeError};

/// The name of a `DCS` reflector, which the packets that begin, keep and end a
/// `DCS` link contain.
///
/// ```
/// use dstar_gateway_core::{Callsign, DcsReflector};
///
/// let reflector: DcsReflector = "dcs001".parse()?;
/// assert_eq!(Callsign::from(reflector).as_bytes(), b"DCS001  ");
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DcsReflector(RoutingCallsign);

/// Reads up to seven characters that begin with `DCS`, in upper or lower case,
/// and turns them into capitals.
///
/// # Errors
///
/// - [`TypeError::InvalidRoutingCallsign`] for text that is no
///   [`RoutingCallsign`]
/// - [`TypeError::InvalidDcsReflector`] for another beginning
impl FromStr for DcsReflector {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.to_ascii_uppercase()
            .parse::<RoutingCallsign>()?
            .try_into()
    }
}

/// Takes a callsign that begins with `DCS` in capitals.
///
/// # Errors
///
/// [`TypeError::InvalidDcsReflector`] for another beginning.
impl TryFrom<RoutingCallsign> for DcsReflector {
    type Error = TypeError;

    fn try_from(callsign: RoutingCallsign) -> Result<Self, Self::Error> {
        if callsign.as_bytes().starts_with(b"DCS") {
            Ok(Self(callsign))
        } else {
            Err(TypeError::InvalidDcsReflector)
        }
    }
}

impl From<DcsReflector> for RoutingCallsign {
    fn from(reflector: DcsReflector) -> Self {
        reflector.0
    }
}

/// Fills the eighth place with a space.
impl From<DcsReflector> for Callsign {
    fn from(reflector: DcsReflector) -> Self {
        reflector.0.into()
    }
}

impl fmt::Display for DcsReflector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_name_is_typed_in_either_case_and_sent_in_capitals() -> TestResult {
        for text in ["DCS001", "dcs001", "Dcs001 "] {
            let reflector: DcsReflector = text.parse()?;
            assert_eq!(reflector.to_string(), "DCS001", "{text:?}");
            let field = Callsign::from(reflector);
            assert_eq!(field.as_bytes(), b"DCS001  ", "{text:?}");
            let same = DcsReflector::try_from(RoutingCallsign::from(reflector));
            assert_eq!(same, Ok(reflector), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn other_names_are_refused() -> TestResult {
        for text in ["REF001", "D001", "DC", "001DCS"] {
            let refused = Err(TypeError::InvalidDcsReflector);
            assert_eq!(text.parse::<DcsReflector>(), refused, "{text:?}");
        }
        for text in ["", "DCS00001"] {
            let refused = Err(TypeError::InvalidRoutingCallsign);
            assert_eq!(text.parse::<DcsReflector>(), refused, "{text:?}");
        }
        assert_eq!(
            DcsReflector::try_from("dcs001".parse::<RoutingCallsign>()?),
            Err(TypeError::InvalidDcsReflector),
            "a packet has the name in capitals"
        );
        Ok(())
    }
}
