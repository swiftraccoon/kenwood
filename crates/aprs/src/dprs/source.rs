//! The station that a D-PRS sentence names as its source.

use checked_newtype::checked_text_traits;

use super::DprsSourceError;

/// The station that sent a D-PRS sentence, in capital letters.
///
/// It has one of three forms:
///
/// - a callsign of one to eight letters and digits, as it fits into a D-STAR
///   header: `W1AW`
/// - a callsign of one to six characters with the module of a D-STAR station:
///   `W1AW-D`
/// - a callsign of one to six characters with an SSID from 0 to 15: `W1AW-7`
///
/// Only the last form and a short callsign alone are AX.25 addresses too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DprsSource(String);

impl DprsSource {
    /// Check the text of a source and turn its letters into capitals.
    ///
    /// # Errors
    ///
    /// Returns [`DprsSourceError`] when the text has none of the three forms.
    /// Blanks around it are an error too.
    pub fn new(text: &str) -> Result<Self, DprsSourceError> {
        let (callsign, suffix) = match text.split_once('-') {
            Some((callsign, suffix)) => (callsign, Some(suffix)),
            None => (text, None),
        };
        if let Some((index, character)) = callsign
            .char_indices()
            .find(|(_, character)| !character.is_ascii_alphanumeric())
        {
            return Err(DprsSourceError::CallsignCharacter { index, character });
        }
        let maximum = if suffix.is_some() { 6 } else { 8 };
        if callsign.is_empty() || callsign.len() > maximum {
            return Err(DprsSourceError::CallsignLength {
                got: callsign.len(),
                maximum,
            });
        }
        if suffix.is_some_and(|suffix| !is_module(suffix) && !is_ssid(suffix)) {
            return Err(DprsSourceError::Suffix);
        }
        Ok(Self(text.to_ascii_uppercase()))
    }

    /// Make the source from a callsign field of a D-STAR header.
    ///
    /// Such a field fills a callsign up with blanks, and its last character can
    /// tell the stations of one callsign apart: `N0CALL C` becomes `N0CALL-C`.
    ///
    /// ```
    /// use aprs::dprs::DprsSource;
    ///
    /// assert_eq!(DprsSource::from_dstar_callsign("W1AW   D")?.as_str(), "W1AW-D");
    /// assert_eq!(DprsSource::from_dstar_callsign("W1AW    ")?.as_str(), "W1AW");
    /// # Ok::<(), aprs::dprs::DprsSourceError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`DprsSourceError`] when the callsign and the character behind
    /// its blanks do not make a source.
    pub fn from_dstar_callsign(field: &str) -> Result<Self, DprsSourceError> {
        let field = field.trim_end_matches(' ');
        match field.split_once(' ') {
            Some((callsign, suffix)) => {
                Self::new(&format!("{callsign}-{}", suffix.trim_start_matches(' ')))
            }
            None => Self::new(field),
        }
    }

    /// The source as it stands in a sentence.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether `suffix` is one letter.
const fn is_module(suffix: &str) -> bool {
    matches!(suffix.as_bytes(), [letter] if letter.is_ascii_alphabetic())
}

/// Whether `suffix` is a number from 0 to 15 in one or two digits.
fn is_ssid(suffix: &str) -> bool {
    matches!(suffix.len(), 1..=2)
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
        && suffix.parse::<u8>().is_ok_and(|ssid| ssid <= 15)
}

checked_text_traits!(DprsSource, DprsSourceError);

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_source_has_one_of_three_forms() -> TestResult {
        for (text, expected) in [
            ("W1AW", "W1AW"),
            ("N0CALL12", "N0CALL12"),
            ("w1aw-d", "W1AW-D"),
            ("n0call-15", "N0CALL-15"),
            ("N0CALL-0", "N0CALL-0"),
            ("N0CALL-07", "N0CALL-07"),
        ] {
            let source: DprsSource = text.parse()?;
            assert_eq!(source.as_str(), expected, "the source of {text:?}");
        }
        for (text, expected) in [
            ("", DprsSourceError::CallsignLength { got: 0, maximum: 8 }),
            (
                "N0CALL123",
                DprsSourceError::CallsignLength { got: 9, maximum: 8 },
            ),
            (
                "N0CALLX-7",
                DprsSourceError::CallsignLength { got: 7, maximum: 6 },
            ),
            ("-7", DprsSourceError::CallsignLength { got: 0, maximum: 6 }),
            (
                " N0CALL",
                DprsSourceError::CallsignCharacter {
                    index: 0,
                    character: ' ',
                },
            ),
            (
                "N0CALL\n",
                DprsSourceError::CallsignCharacter {
                    index: 6,
                    character: '\n',
                },
            ),
            (
                "N0,CALL",
                DprsSourceError::CallsignCharacter {
                    index: 2,
                    character: ',',
                },
            ),
            (
                "N0CÄLL",
                DprsSourceError::CallsignCharacter {
                    index: 3,
                    character: 'Ä',
                },
            ),
            ("N0CALL-", DprsSourceError::Suffix),
            ("N0CALL-16", DprsSourceError::Suffix),
            ("N0CALL-007", DprsSourceError::Suffix),
            ("N0CALL-A-B", DprsSourceError::Suffix),
            ("N0CALL-AB", DprsSourceError::Suffix),
            ("N0CALL-*", DprsSourceError::Suffix),
        ] {
            assert_eq!(
                DprsSource::new(text),
                Err(expected),
                "the reason against {text:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_module_of_a_dstar_callsign_follows_a_hyphen() -> TestResult {
        for (field, expected) in [
            ("N0CALL C", "N0CALL-C"),
            ("W1AW   D", "W1AW-D"),
            ("W1AW   7", "W1AW-7"),
            ("W1AW    ", "W1AW"),
            ("W1AW", "W1AW"),
            ("N0CALL12", "N0CALL12"),
        ] {
            assert_eq!(
                DprsSource::from_dstar_callsign(field)?.as_str(),
                expected,
                "the source of {field:?}"
            );
        }
        for field in [
            "        ", "", "       C", "W1AW 1 D", "W1AW  AB", "W1/W    ",
        ] {
            assert!(
                DprsSource::from_dstar_callsign(field).is_err(),
                "{field:?} is no callsign field"
            );
        }
        Ok(())
    }
}
