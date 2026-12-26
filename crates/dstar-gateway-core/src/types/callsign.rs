//! The callsign fields of a D-STAR header.

use std::fmt;
use std::str::FromStr;

use super::type_error::{TextFieldError, TypeError};
use super::wire_text::{WireTextError, padded, trimmed_printable_ascii, write_field};

/// A callsign field of a D-STAR header: eight bytes, filled up with spaces.
///
/// [`str::parse`] checks a callsign that is to be sent. A received field comes
/// from [`Self::from_wire_bytes`] and keeps all its bytes, whether they are
/// text or not.
///
/// `Display` writes the text without the spaces at its end, or every byte in
/// hexadecimal if the field is no text.
///
/// ```
/// use dstar_gateway_core::Callsign;
///
/// let callsign: Callsign = "W1AW".parse()?;
/// assert_eq!(callsign.as_bytes(), b"W1AW    ");
/// assert_eq!(callsign.to_string(), "W1AW");
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "call-sign")]
#[doc(alias = "operator")]
pub struct Callsign([u8; 8]);

impl Callsign {
    /// The field as it was received.
    ///
    /// Reflectors pass on headers with bytes that are no text. Like
    /// `ircDDBGateway/Common/HeaderData.cpp:619-623`, this takes them all.
    #[must_use]
    pub const fn from_wire_bytes(bytes: [u8; 8]) -> Self {
        Self(bytes)
    }

    /// The field as it is sent.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    /// The text without the spaces at its end.
    ///
    /// # Errors
    ///
    /// [`WireTextError`] for the first byte that is not printable ASCII. Only a
    /// received field can have one.
    pub fn text(&self) -> Result<&str, WireTextError> {
        trimmed_printable_ascii(&self.0)
    }
}

/// Reads one to eight characters of printable ASCII. Spaces at the end do not
/// count, and small letters stay as they are.
///
/// # Errors
///
/// [`TypeError::InvalidCallsign`], with the reason.
impl FromStr for Callsign {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.trim_end_matches(' ').is_empty() {
            return Err(TypeError::InvalidCallsign {
                reason: TextFieldError::Empty,
            });
        }
        padded(text)
            .map(Self)
            .map_err(|reason| TypeError::InvalidCallsign { reason })
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_field(&self.0, formatter)
    }
}

impl fmt::Debug for Callsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Callsign")
            .field("bytes", &self.0)
            .field("text", &self.text())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn text_fills_the_field_up_with_spaces() -> TestResult {
        for (text, field) in [
            ("W1AW", b"W1AW    "),
            ("W1AW          ", b"W1AW    "),
            ("N0CALL C", b"N0CALL C"),
            ("w1aw", b"w1aw    "),
        ] {
            let callsign: Callsign = text.parse()?;
            assert_eq!(callsign.as_bytes(), field, "{text:?}");
            assert_eq!(callsign.text(), Ok(text.trim_end()), "{text:?}");
            assert_eq!(callsign.to_string(), text.trim_end(), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn text_that_is_no_callsign_tells_why() {
        for (text, reason) in [
            ("", TextFieldError::Empty),
            ("   ", TextFieldError::Empty),
            ("VERYLONG1", TextFieldError::TooLong { got: 9, max: 8 }),
            (
                "W\u{e9}1AW",
                TextFieldError::NonPrintable {
                    offset: 1,
                    byte: 0xC3,
                },
            ),
            // A line end is no padding.
            (
                "W1AW\n",
                TextFieldError::NonPrintable {
                    offset: 4,
                    byte: b'\n',
                },
            ),
        ] {
            assert_eq!(
                text.parse::<Callsign>(),
                Err(TypeError::InvalidCallsign { reason }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_received_field_keeps_bytes_that_are_no_text() {
        for (field, index, byte, display) in [
            (
                *b"A\xC3C     ",
                1,
                0xC3,
                "<invalid wire bytes: 41 C3 43 20 20 20 20 20>",
            ),
            (
                *b"\x001AW    ",
                0,
                0,
                "<invalid wire bytes: 00 31 41 57 20 20 20 20>",
            ),
        ] {
            let callsign = Callsign::from_wire_bytes(field);
            assert_eq!(callsign.as_bytes(), &field, "the bytes");
            assert_eq!(callsign.text(), Err(WireTextError { index, byte }), "text");
            assert_eq!(callsign.to_string(), display, "display form");
        }
    }

    #[test]
    fn the_debug_form_has_the_bytes_and_the_text() {
        let callsign = Callsign::from_wire_bytes(*b"W1AW    ");
        assert_eq!(
            format!("{callsign:?}"),
            r#"Callsign { bytes: [87, 49, 65, 87, 32, 32, 32, 32], text: Ok("W1AW") }"#
        );
    }
}
