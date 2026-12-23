//! The names of reflectors.

use std::fmt;
use std::str::FromStr;

use super::callsign::Callsign;
use super::protocol_kind::ProtocolKind;
use super::type_error::TypeError;

/// The name of a reflector, such as `REF030`, `XRF012`, `XLX307` or `DCS001`.
///
/// Its first three characters tell the protocol.
///
/// ```
/// use dstar_gateway_core::{ProtocolKind, ReflectorCallsign};
///
/// let reflector: ReflectorCallsign = "XRF012".parse()?;
/// assert_eq!(reflector.protocol(), ProtocolKind::DExtra);
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "reflector")]
#[doc(alias = "reflector-name")]
pub struct ReflectorCallsign {
    callsign: Callsign,
    protocol: ProtocolKind,
}

impl ReflectorCallsign {
    /// The protocol that the name stands for, by the rule of
    /// [`ProtocolKind::from_reflector_prefix`].
    #[must_use]
    pub const fn protocol(self) -> ProtocolKind {
        self.protocol
    }
}

/// Reads a callsign that begins with `REF`, `XRF`, `XLX` or `DCS`, in upper or
/// lower case. Small letters stay as they are.
///
/// # Errors
///
/// - [`TypeError::InvalidCallsign`] for text that is no [`Callsign`]
/// - [`TypeError::InvalidReflectorCallsign`] for another beginning
impl FromStr for ReflectorCallsign {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self {
            callsign: text.parse()?,
            protocol: ProtocolKind::from_reflector_prefix(text)
                .ok_or(TypeError::InvalidReflectorCallsign)?,
        })
    }
}

impl From<ReflectorCallsign> for Callsign {
    fn from(reflector: ReflectorCallsign) -> Self {
        reflector.callsign
    }
}

impl fmt::Display for ReflectorCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.callsign.fmt(formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::super::TextFieldError;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_name_of_a_reflector_tells_its_protocol() -> TestResult {
        for (name, protocol) in [
            ("REF030", ProtocolKind::DPlus),
            ("ref030", ProtocolKind::DPlus),
            ("XRF012", ProtocolKind::DExtra),
            ("XLX307", ProtocolKind::DExtra),
            ("DCS001", ProtocolKind::Dcs),
        ] {
            let reflector: ReflectorCallsign = name.parse()?;
            assert_eq!(reflector.protocol(), protocol, "protocol of {name}");
            assert_eq!(reflector.to_string(), name, "text of {name}");
            assert_eq!(Callsign::from(reflector), name.parse()?, "field of {name}");
        }
        Ok(())
    }

    #[test]
    fn another_callsign_is_no_reflector() {
        for (text, error) in [
            ("W1AW", TypeError::InvalidReflectorCallsign),
            (
                "REF030123456",
                TypeError::InvalidCallsign {
                    reason: TextFieldError::TooLong { got: 12, max: 8 },
                },
            ),
        ] {
            assert_eq!(text.parse::<ReflectorCallsign>(), Err(error), "{text}");
        }
    }
}
