//! Remote control of another Kenwood transceiver by radio, with the TH-D75A
//! only.
//!
//! The TH-D75A sends DTMF tones to a mobile transceiver that has the function
//! Remote Control and the same secret code (Menu 946). In the United States,
//! the FCC allows such codes in the 440 MHz band only.
//!
//! The tones are `AXXX#YA#`: `XXX` is the secret code, `Y` one of these
//! commands:
//!
//! | Y | Name on the display | What the other radio does |
//! |---|---------------------|---------------------------|
//! | 0 | LOW | changes its transmit power |
//! | 1 | On | DCS on, reverse on, tone alert on |
//! | 2 | TONE On | tone on |
//! | 3 | CTCSS On | CTCSS on |
//! | 4 | Off | DCS off, reverse off, tone alert off |
//! | 5 | TONE Off | tone off |
//! | 6 | CTCSS Off | CTCSS off |
//! | 7 | CALL | goes to the call channel |
//! | 8 | VFO | goes to VFO mode |
//! | 9 | MR | goes to memory mode |
//! | A | Freq. Enter | takes a frequency or channel number |
//! | B | Tone Select | takes a DCS code, a tone or a CTCSS tone |
//! | C | REPEATER On | repeater on |
//! | D | REPEATER Off | repeater off |
//! | \* | DOWN | one step or channel down |
//! | # | UP | one step or channel up |

use crate::error::ValidationError;

/// Secret code of the remote control: three digits, `000` to `999` (Menu 946).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteControlCode(String);

impl RemoteControlCode {
    /// Digits of a code.
    pub const LEN: usize = 3;

    /// Checks a code.
    ///
    /// # Errors
    ///
    /// [`ValidationError::RemoteControlCodeLength`] unless `code` has three bytes,
    /// [`ValidationError::InvalidRemoteControlCodeDigit`] at the first character
    /// that is not a digit.
    pub fn new(code: &str) -> Result<Self, ValidationError> {
        if code.len() != Self::LEN {
            return Err(ValidationError::RemoteControlCodeLength { len: code.len() });
        }
        if let Some((offset, value)) = code
            .char_indices()
            .find(|(_, character)| !character.is_ascii_digit())
        {
            return Err(ValidationError::InvalidRemoteControlCodeDigit { offset, value });
        }
        Ok(Self(code.to_owned()))
    }

    /// The three digits.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_control_code_valid() -> Result<(), Box<dyn std::error::Error>> {
        let code = RemoteControlCode::new("123")?;
        assert_eq!(code.as_str(), "123");
        Ok(())
    }

    #[test]
    fn remote_control_code_accepts_leading_zeroes() -> Result<(), Box<dyn std::error::Error>> {
        let code = RemoteControlCode::new("007")?;
        assert_eq!(code.as_str(), "007");
        Ok(())
    }

    #[test]
    fn remote_control_code_too_short() {
        assert!(matches!(
            RemoteControlCode::new("12"),
            Err(ValidationError::RemoteControlCodeLength { len: 2 })
        ));
    }

    #[test]
    fn remote_control_code_too_long() {
        assert!(matches!(
            RemoteControlCode::new("1234"),
            Err(ValidationError::RemoteControlCodeLength { len: 4 })
        ));
    }

    #[test]
    fn remote_control_code_rejects_non_decimal_characters() {
        assert!(matches!(
            RemoteControlCode::new("12A"),
            Err(ValidationError::InvalidRemoteControlCodeDigit {
                offset: 2,
                value: 'A'
            })
        ));
        assert!(matches!(
            RemoteControlCode::new("1#3"),
            Err(ValidationError::InvalidRemoteControlCodeDigit {
                offset: 1,
                value: '#'
            })
        ));
    }
}
