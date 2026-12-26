//! The ten `EchoLink` memories (Menu 164).
//!
//! `EchoLink` connects radio stations through the internet; DTMF tones to a
//! repeater control it. The memories are separate from the DTMF memories and
//! hold no frequency, tone or power.
//!
//! | Memory holds | The radio can send |
//! |--------------|--------------------|
//! | a code | the code |
//! | only a name | the callsign as digits, with `C` before it and `#` after it ("Connect by Call") |
//!
//! "Query by Call" sends the callsign as digits with `07` before it.

use crate::error::ValidationError;

/// One of the ten `EchoLink` memories.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EchoLinkMemory {
    /// Number of the memory.
    pub slot: EchoLinkSlot,
    /// Name or callsign of the station.
    pub name: EchoLinkName,
    /// Node number of the station or another DTMF code.
    pub code: EchoLinkCode,
}

/// Number of an `EchoLink` memory, 0 to 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EchoLinkSlot(u8);

impl EchoLinkSlot {
    /// Last memory.
    pub const MAX: u8 = 9;

    /// Number of memories.
    pub const COUNT: usize = 10;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::EchoLinkSlotOutOfRange`] above 9.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index <= Self::MAX {
            Ok(Self(index))
        } else {
            Err(ValidationError::EchoLinkSlotOutOfRange { index })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Name or callsign in an `EchoLink` memory, up to 8 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct EchoLinkName(String);

impl EchoLinkName {
    /// Most bytes of a name.
    pub const MAX_LEN: usize = 8;

    /// Checks the length of a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::EchoLinkNameTooLong`] above 8 bytes.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        if text.len() <= Self::MAX_LEN {
            Ok(Self(text.to_owned()))
        } else {
            Err(ValidationError::EchoLinkNameTooLong { len: text.len() })
        }
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Code in an `EchoLink` memory: up to 8 of `0`-`9`, `A`-`D`, `*` and `#`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct EchoLinkCode(String);

impl EchoLinkCode {
    /// Most digits.
    pub const MAX_LEN: usize = 8;

    /// Checks a row of digits. Letters must be capitals.
    ///
    /// # Errors
    ///
    /// [`ValidationError::EchoLinkCodeTooLong`] above 8 digits,
    /// [`ValidationError::InvalidEchoLinkCodeDigit`] at the first other character.
    pub fn new(code: &str) -> Result<Self, ValidationError> {
        if code.len() > Self::MAX_LEN {
            return Err(ValidationError::EchoLinkCodeTooLong { len: code.len() });
        }
        if let Some((offset, value)) = code
            .char_indices()
            .find(|(_, c)| !super::dtmf::is_valid_dtmf(*c))
        {
            return Err(ValidationError::InvalidEchoLinkCodeDigit { offset, value });
        }
        Ok(Self(code.to_owned()))
    }

    /// The digits.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the memory has no code.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echolink_slot_valid_range() {
        for i in 0u8..=9 {
            assert!(EchoLinkSlot::new(i).is_ok());
        }
    }

    #[test]
    fn echolink_slot_invalid() {
        assert!(matches!(
            EchoLinkSlot::new(10),
            Err(ValidationError::EchoLinkSlotOutOfRange { index: 10 })
        ));
    }

    #[test]
    fn echolink_slot_index() -> Result<(), Box<dyn std::error::Error>> {
        let slot = EchoLinkSlot::new(5)?;
        assert_eq!(slot.as_raw(), 5);
        Ok(())
    }

    #[test]
    fn echolink_name_valid() -> Result<(), Box<dyn std::error::Error>> {
        let name = EchoLinkName::new("W1AW")?;
        assert_eq!(name.as_str(), "W1AW");
        Ok(())
    }

    #[test]
    fn echolink_name_max_length() -> Result<(), Box<dyn std::error::Error>> {
        let name = EchoLinkName::new("12345678")?;
        assert_eq!(name.as_str().len(), 8);
        Ok(())
    }

    #[test]
    fn echolink_name_too_long() {
        assert!(matches!(
            EchoLinkName::new("123456789"),
            Err(ValidationError::EchoLinkNameTooLong { len: 9 })
        ));
    }

    #[test]
    fn echolink_code_valid() -> Result<(), Box<dyn std::error::Error>> {
        let code = EchoLinkCode::new("12A*34#D")?;
        assert_eq!(code.as_str(), "12A*34#D");
        assert!(!code.is_empty());
        Ok(())
    }

    #[test]
    fn echolink_code_short() -> Result<(), Box<dyn std::error::Error>> {
        let code = EchoLinkCode::new("1")?;
        assert_eq!(code.as_str(), "1");
        Ok(())
    }

    #[test]
    fn echolink_code_empty() -> Result<(), Box<dyn std::error::Error>> {
        let code = EchoLinkCode::new("")?;
        assert!(code.is_empty());
        Ok(())
    }

    #[test]
    fn echolink_code_too_long() {
        assert!(matches!(
            EchoLinkCode::new("123456789"),
            Err(ValidationError::EchoLinkCodeTooLong { len: 9 })
        ));
    }

    #[test]
    fn echolink_code_rejects_non_dtmf_letter() {
        assert!(matches!(
            EchoLinkCode::new("12E456"),
            Err(ValidationError::InvalidEchoLinkCodeDigit {
                offset: 2,
                value: 'E'
            })
        ));
    }

    #[test]
    fn echolink_code_rejects_space() {
        assert!(matches!(
            EchoLinkCode::new("12 456"),
            Err(ValidationError::InvalidEchoLinkCodeDigit {
                offset: 2,
                value: ' '
            })
        ));
    }
}
