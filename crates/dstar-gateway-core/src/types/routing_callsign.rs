//! Callsigns that leave the eighth place to a module.

use std::fmt;
use std::str::FromStr;

use super::wire_text::{debug_field, padded};
use super::{Callsign, TypeError};
use crate::bytes::joined;

/// The callsign of a station, repeater or reflector without its module: seven
/// bytes, filled up with spaces.
///
/// In a link request and in the repeater fields of a header the letter of a
/// [`Module`](super::Module) takes the eighth place. A
/// [`RepeaterIdentity`](super::RepeaterIdentity) has both.
///
/// ```
/// use dstar_gateway_core::{Callsign, RoutingCallsign};
///
/// let callsign: RoutingCallsign = "W1AW".parse()?;
/// assert_eq!(callsign.as_bytes(), b"W1AW   ");
/// assert_eq!(Callsign::from(callsign).as_bytes(), b"W1AW    ");
/// assert!("N0CALL C".parse::<RoutingCallsign>().is_err());
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoutingCallsign([u8; 7]);

impl RoutingCallsign {
    /// The first seven bytes of a field.
    ///
    /// # Errors
    ///
    /// [`TypeError::InvalidRoutingCallsign`] for seven spaces and for a byte
    /// that is not printable ASCII.
    pub const fn from_padded_bytes(bytes: [u8; 7]) -> Result<Self, TypeError> {
        let mut remaining = bytes.as_slice();
        let mut nonspace = false;
        while let Some((&byte, tail)) = remaining.split_first() {
            if byte < b' ' || byte > b'~' {
                return Err(TypeError::InvalidRoutingCallsign);
            }
            nonspace |= byte != b' ';
            remaining = tail;
        }
        if nonspace {
            Ok(Self(bytes))
        } else {
            Err(TypeError::InvalidRoutingCallsign)
        }
    }

    /// The seven bytes as they are sent.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 7] {
        &self.0
    }
}

/// Reads one to seven characters of printable ASCII. Spaces at the end do not
/// count, and small letters stay as they are.
///
/// # Errors
///
/// [`TypeError::InvalidRoutingCallsign`] for all other text.
impl FromStr for RoutingCallsign {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = padded(text).map_err(|_reason| TypeError::InvalidRoutingCallsign)?;
        Self::from_padded_bytes(bytes)
    }
}

/// Takes a field whose eighth byte is a space.
///
/// # Errors
///
/// [`TypeError::InvalidRoutingCallsign`] for a field with another character
/// there, for one of eight spaces, and for one that is no text.
impl TryFrom<Callsign> for RoutingCallsign {
    type Error = TypeError;

    fn try_from(callsign: Callsign) -> Result<Self, Self::Error> {
        match *callsign.as_bytes() {
            [bytes @ .., b' '] => Self::from_padded_bytes(bytes),
            _ => Err(TypeError::InvalidRoutingCallsign),
        }
    }
}

/// Fills the eighth place with a space.
impl From<RoutingCallsign> for Callsign {
    fn from(callsign: RoutingCallsign) -> Self {
        Self::from_wire_bytes(joined(&[&callsign.0, b" "]))
    }
}

impl fmt::Display for RoutingCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Callsign::from(*self), formatter)
    }
}

impl fmt::Debug for RoutingCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        debug_field("RoutingCallsign", &self.0, formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_callsign_leaves_the_eighth_place_free() -> TestResult {
        for (text, field) in [("W1AW", b"W1AW    "), ("ABCDEFG ", b"ABCDEFG ")] {
            let callsign: RoutingCallsign = text.parse()?;
            let whole = Callsign::from(callsign);
            assert_eq!(whole.as_bytes(), field, "{text:?}");
            assert_eq!(RoutingCallsign::try_from(whole)?, callsign, "{text:?}");
            assert_eq!(callsign.to_string(), text.trim_end(), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn the_debug_form_is_readable() -> TestResult {
        let callsign: RoutingCallsign = "W1AW".parse()?;
        assert_eq!(
            format!("{callsign:?}"),
            r#"RoutingCallsign("W1AW")"#,
            "text"
        );
        Ok(())
    }

    #[test]
    fn what_does_not_fit_is_refused_and_never_cut() {
        let refused = Err(TypeError::InvalidRoutingCallsign);
        for text in ["", "  ", "OPERATOR", "A\tB", "\u{e9}"] {
            assert_eq!(text.parse::<RoutingCallsign>(), refused, "{text:?}");
        }
        for field in [
            *b"OPERATOR",
            *b"W1AW   B",
            *b"W1AW\0   ",
            *b"W1AW   \0",
            *b"        ",
        ] {
            let callsign = Callsign::from_wire_bytes(field);
            assert_eq!(RoutingCallsign::try_from(callsign), refused, "{callsign:?}");
        }
    }
}
