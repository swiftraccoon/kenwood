//! The suffix behind the callsign of a station.

use std::fmt;
use std::str::FromStr;

use super::type_error::TypeError;
use super::wire_text::{WireTextError, padded, trimmed_printable_ascii, write_field};

/// The suffix behind the callsign of a station in a D-STAR header: four bytes,
/// filled up with spaces.
///
/// Stations put a tag there, such as `/P`, `/M` or `ECHO`. As in a
/// [`Callsign`](super::Callsign), [`str::parse`] checks a suffix that is to be
/// sent, and a received one keeps all its bytes.
///
/// `Display` writes the text without the spaces at its end, or every byte in
/// hexadecimal if the field is no text.
///
/// ```
/// use dstar_gateway_core::Suffix;
///
/// let suffix: Suffix = "/P".parse()?;
/// assert_eq!(suffix.as_bytes(), b"/P  ");
/// assert_eq!("".parse::<Suffix>()?, Suffix::EMPTY);
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "callsign-suffix")]
#[doc(alias = "operator-suffix")]
pub struct Suffix([u8; 4]);

impl Suffix {
    /// No suffix: four spaces.
    pub const EMPTY: Self = Self(*b"    ");

    /// The field as it was received.
    #[must_use]
    pub const fn from_wire_bytes(bytes: [u8; 4]) -> Self {
        Self(bytes)
    }

    /// The field as it is sent.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 4] {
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

/// Reads up to four characters of printable ASCII. Spaces at the end do not
/// count, and small letters stay as they are.
///
/// # Errors
///
/// [`TypeError::InvalidSuffix`], with the reason.
impl FromStr for Suffix {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        padded(text)
            .map(Self)
            .map_err(|reason| TypeError::InvalidSuffix { reason })
    }
}

impl fmt::Display for Suffix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_field(&self.0, formatter)
    }
}

impl fmt::Debug for Suffix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Suffix")
            .field("bytes", &self.0)
            .field("text", &self.text())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::super::TextFieldError;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn text_fills_the_field_up_with_spaces() -> TestResult {
        for (text, field) in [
            ("P", b"P   "),
            ("ECHO", b"ECHO"),
            ("ECHO  ", b"ECHO"),
            ("", Suffix::EMPTY.as_bytes()),
        ] {
            let suffix: Suffix = text.parse()?;
            assert_eq!(suffix.as_bytes(), field, "{text:?}");
            assert_eq!(suffix.text(), Ok(text.trim_end()), "{text:?}");
            assert_eq!(suffix.to_string(), text.trim_end(), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn text_that_is_no_suffix_tells_why() {
        for (text, reason) in [
            ("TOOLONG", TextFieldError::TooLong { got: 7, max: 4 }),
            (
                "\u{e9}",
                TextFieldError::NonPrintable {
                    offset: 0,
                    byte: 0xC3,
                },
            ),
            // A tab is no padding.
            (
                "P\t",
                TextFieldError::NonPrintable {
                    offset: 1,
                    byte: b'\t',
                },
            ),
        ] {
            assert_eq!(
                text.parse::<Suffix>(),
                Err(TypeError::InvalidSuffix { reason }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_received_field_keeps_bytes_that_are_no_text() {
        let suffix = Suffix::from_wire_bytes(*b"A\xC3C ");
        assert_eq!(suffix.as_bytes(), b"A\xC3C ", "the bytes");
        assert_eq!(
            suffix.text(),
            Err(WireTextError {
                index: 1,
                byte: 0xC3,
            }),
            "text"
        );
        assert_eq!(
            suffix.to_string(),
            "<invalid wire bytes: 41 C3 43 20>",
            "display form"
        );
    }

    #[test]
    fn the_debug_form_has_the_bytes_and_the_text() {
        assert_eq!(
            format!("{:?}", Suffix::from_wire_bytes(*b"P   ")),
            r#"Suffix { bytes: [80, 32, 32, 32], text: Ok("P") }"#,
            "debug form"
        );
    }
}
