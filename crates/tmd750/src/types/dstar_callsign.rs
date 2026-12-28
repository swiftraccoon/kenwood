//! A callsign in the lists of D-STAR repeaters, hotspots and callsigns.

use checked_newtype::checked_text_traits;

use super::{StoredCallsign, UrCallsign};
use crate::error::ValidationError;

/// The letters that the eighth place of a callsign for Direct Mode cannot have.
pub(crate) const RESERVED_MODULES: [u8; 3] = *b"GIS";

/// The callsign of a repeater, gateway or station: one to eight of the
/// characters `A` to `Z`, `0` to `9`, `/` and space.
///
/// ```
/// use kenwood_tmd750::types::DstarCallsign;
///
/// let station: DstarCallsign = "W1AW".parse()?;
/// assert_eq!(station.to_string(), "W1AW");
/// assert!("w1aw".parse::<DstarCallsign>().is_err());
///
/// let repeater = DstarCallsign::with_module("W1AW", 'B')?;
/// assert_eq!(repeater.as_str(), "W1AW   B");
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// The radio takes no other characters in its lists. Spaces at the end say
/// nothing, so this type leaves them out: `W1AW` is the same as `W1AW` with
/// four spaces.
///
/// The histories of the radio hold what was received, whatever it is, as a
/// [`StoredCallsign`]. `DstarCallsign::try_from` takes such a one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DstarCallsign([u8; Self::MAX_LEN]);

checked_text_traits!(DstarCallsign, ValidationError);

impl DstarCallsign {
    /// The greatest length.
    pub const MAX_LEN: usize = 8;
    /// `DIRECT`, which stands for no repeater and for no gateway.
    pub const DIRECT: Self = Self(*b"DIRECT\0\0");

    /// Check a callsign.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::EmptyCallsign`] for a text without a character
    /// or with spaces alone, and [`ValidationError::InvalidCallsignText`] for more
    /// than eight characters or another one.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        let trimmed = text.trim_end_matches(' ');
        if trimmed.is_empty() {
            return Err(ValidationError::EmptyCallsign);
        }
        let known = |byte: u8| {
            byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b' ' | b'/')
        };
        if trimmed.len() > Self::MAX_LEN || !trimmed.bytes().all(known) {
            return Err(ValidationError::InvalidCallsignText {
                text: text.to_owned(),
            });
        }
        let mut bytes = [0; Self::MAX_LEN];
        for (stored, byte) in bytes.iter_mut().zip(trimmed.bytes()) {
            *stored = byte;
        }
        Ok(Self(bytes))
    }

    /// The callsign of a repeater or gateway: `callsign`, spaces up to the seventh
    /// character, and the letter of its module as the eighth.
    ///
    /// A gateway has the letter `G`.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::EmptyCallsign`] for a callsign without a
    /// character, and [`ValidationError::InvalidCallsignText`] for one with more
    /// than seven, for a module that is not a letter from `A` to `Z`, and as
    /// [`Self::new`].
    pub fn with_module(callsign: &str, module: char) -> Result<Self, ValidationError> {
        let station = Self::new(callsign)?;
        let text = format!("{:<7}{module}", station.as_str());
        if module.is_ascii_uppercase() {
            Self::new(&text)
        } else {
            Err(ValidationError::InvalidCallsignText { text })
        }
    }

    /// The letter of the module, in the eighth place. `None` when there is none.
    ///
    /// ```
    /// use kenwood_tmd750::types::DstarCallsign;
    ///
    /// assert_eq!(DstarCallsign::new("W1AW   B")?.module(), Some('B'));
    /// assert_eq!(DstarCallsign::new("W1AW")?.module(), None);
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub fn module(self) -> Option<char> {
        let [.., last] = self.0;
        last.is_ascii_uppercase().then_some(char::from(last))
    }

    /// The callsign of the gateway that the radio is for itself in Direct Mode,
    /// when its own callsign is this one: the same with another letter in the
    /// eighth place.
    ///
    /// The own callsign belongs into Menu 651 and needs a letter there, too. This
    /// one belongs into Menu 660. It gets the next letter that the radio takes,
    /// which are all but `G`, `I` and `S`. Take [`Self::with_module`] for another
    /// one.
    ///
    /// ```no_run
    /// use kenwood_tmd750::types::DstarCallsign;
    /// use kenwood_tmd750::{Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let own = DstarCallsign::with_module("W1AW", 'A')?;
    /// let gateway = own.direct_mode_gateway();
    /// assert_eq!(gateway.as_str(), "W1AW   B");
    ///
    /// let changes = [
    ///     Setting::DvGatewayMyCallsign1.to(own)?,
    ///     Setting::DvGatewayMyCallsign.to("Callsign 1")?,
    ///     Setting::DvGatewayCallsign.to(gateway)?,
    ///     // Where the callsign is registered.
    ///     Setting::DvGatewayRepeaterServer.to("gateway.example.com")?,
    ///     Setting::Wlan.to("On")?,
    ///     Setting::DvGatewayMode.to("Direct Mode")?,
    /// ];
    /// let report = TmD750::find()?
    ///     .change_settings("before.d750", changes)
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn direct_mode_gateway(self) -> Self {
        let own = self.module();
        let letter = (b'A'..=b'Z')
            .filter(|letter| !RESERVED_MODULES.contains(letter))
            .find(|letter| Some(char::from(*letter)) > own)
            .unwrap_or(b'A');
        let mut bytes = self.0.map(|byte| if byte == 0 { b' ' } else { byte });
        let [.., last] = &mut bytes;
        *last = letter;
        Self(bytes)
    }

    /// The callsign without spaces at its end.
    #[must_use]
    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&byte| byte == 0);
        let text = self.0.get(..end.unwrap_or(Self::MAX_LEN));
        text.and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }

    /// The callsign in the eight bytes of a list, filled with NUL.
    pub(crate) const fn to_bytes(self) -> [u8; Self::MAX_LEN] {
        self.0
    }
}

/// The form in which the radio stores the callsign, filled with NUL.
impl From<DstarCallsign> for StoredCallsign {
    fn from(callsign: DstarCallsign) -> Self {
        Self::from_bytes(callsign.0)
    }
}

/// The callsign that a history or a channel holds.
///
/// The error is that of [`DstarCallsign::new`].
impl TryFrom<StoredCallsign> for DstarCallsign {
    type Error = ValidationError;
    fn try_from(stored: StoredCallsign) -> Result<Self, Self::Error> {
        if stored.is_padded_text() {
            Self::new(&stored.text())
        } else {
            Err(ValidationError::InvalidCallsignText {
                text: stored.text(),
            })
        }
    }
}

/// The callsign as the one to call.
impl From<DstarCallsign> for UrCallsign {
    fn from(callsign: DstarCallsign) -> Self {
        Self::new(callsign.as_str())
            .unwrap_or_else(|_| unreachable!("both callsigns have the same characters"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Setting;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_callsign_has_one_to_eight_known_characters() -> TestResult {
        for text in ["A", "W1AW", "N0CALL/P", "W1AW   B", "/W1AW B", "       E"] {
            let callsign = DstarCallsign::new(text)?;
            assert_eq!(callsign.as_str(), text);
            assert_eq!(UrCallsign::from(callsign).as_str(), text);
        }
        for text in ["", " ", "        ", "            "] {
            let refused = DstarCallsign::new(text);
            assert!(
                matches!(refused, Err(ValidationError::EmptyCallsign)),
                "{text:?}: {refused:?}"
            );
        }
        for text in [
            "w1aw",
            "W1AW-7",
            "W1AW\0",
            "N0CALL/P1",
            "W1AW\u{e9}",
            "W1AW*",
        ] {
            let refused = DstarCallsign::new(text);
            assert!(
                matches!(&refused, Err(ValidationError::InvalidCallsignText { text: named }) if named == text),
                "{text:?}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn spaces_at_the_end_say_nothing() -> TestResult {
        let callsign = DstarCallsign::new("W1AW")?;
        assert_eq!(DstarCallsign::new("W1AW         ")?, callsign);
        assert_eq!(callsign.to_bytes(), *b"W1AW\0\0\0\0");
        for stored in [*b"W1AW    ", *b"W1AW\0\0\0\0", *b"W1AW  \0\0"] {
            let stored = StoredCallsign::from_bytes(stored);
            assert_eq!(DstarCallsign::try_from(stored)?, callsign);
        }
        Ok(())
    }

    #[test]
    fn a_module_is_the_eighth_character() -> TestResult {
        for (callsign, module, text) in [
            ("W1AW", 'B', "W1AW   B"),
            ("W1AW  ", 'G', "W1AW   G"),
            ("N0CALL9", 'C', "N0CALL9C"),
        ] {
            assert_eq!(DstarCallsign::with_module(callsign, module)?.as_str(), text);
        }
        for (callsign, module) in [
            ("N0CALL/P", 'B'),
            ("W1AW", 'b'),
            ("W1AW", ' '),
            ("W1AW", '1'),
        ] {
            let refused = DstarCallsign::with_module(callsign, module);
            assert!(
                matches!(refused, Err(ValidationError::InvalidCallsignText { .. })),
                "{callsign:?} {module:?}: {refused:?}"
            );
        }
        let refused = DstarCallsign::with_module("  ", 'B');
        assert!(
            matches!(refused, Err(ValidationError::EmptyCallsign)),
            "{refused:?}"
        );
        Ok(())
    }

    #[test]
    fn the_gateway_of_direct_mode_has_another_letter() -> TestResult {
        for (own, module, gateway) in [
            ("W1AW", None, "W1AW   A"),
            ("W1AW   A", Some('A'), "W1AW   B"),
            ("W1AW   F", Some('F'), "W1AW   H"),
            ("W1AW   H", Some('H'), "W1AW   J"),
            ("W1AW   R", Some('R'), "W1AW   T"),
            ("W1AW   Z", Some('Z'), "W1AW   A"),
            ("N0CALL9C", Some('C'), "N0CALL9D"),
            ("N0CALL99", None, "N0CALL9A"),
        ] {
            let own = DstarCallsign::new(own)?;
            assert_eq!(own.module(), module, "{own}");
            assert_eq!(own.direct_mode_gateway().as_str(), gateway, "{own}");
        }
        for letter in 'A'..='Z' {
            let own = DstarCallsign::with_module("W1AW", letter)?;
            let gateway = own.direct_mode_gateway();
            assert_ne!(gateway, own);
            let _change = Setting::DvGatewayCallsign.to(gateway)?;
        }
        Ok(())
    }

    #[test]
    fn a_received_callsign_is_checked() {
        for bytes in [*b"W1AW\0\0\0B", [0xFF; 8], *b"w1aw    "] {
            let refused = DstarCallsign::try_from(StoredCallsign::from_bytes(bytes));
            assert!(
                matches!(refused, Err(ValidationError::InvalidCallsignText { .. })),
                "{bytes:?}: {refused:?}"
            );
        }
        let refused = DstarCallsign::try_from(StoredCallsign::from_bytes([0; 8]));
        assert!(
            matches!(refused, Err(ValidationError::EmptyCallsign)),
            "{refused:?}"
        );
    }

    #[test]
    fn a_callsign_is_stored_with_nul_behind_it() -> TestResult {
        let stored = StoredCallsign::from(DstarCallsign::new("W1AW")?);
        assert_eq!(stored, StoredCallsign::new("W1AW")?);
        assert_eq!(
            StoredCallsign::from(DstarCallsign::DIRECT),
            StoredCallsign::DIRECT
        );
        assert_eq!(DstarCallsign::DIRECT, DstarCallsign::new("DIRECT")?);
        Ok(())
    }
}
