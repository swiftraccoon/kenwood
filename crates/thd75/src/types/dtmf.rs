//! DTMF settings and memories.
//!
//! | Menu | Setting |
//! |------|---------|
//! | 160 | length of a tone, see [`DtmfToneDuration`]; default 100 ms |
//! | 161 | length of a pause, see [`DtmfPause`]; default 500 ms |
//! | 162 | TX hold: the radio goes on transmitting for 2 seconds after a DTMF key; default off |
//! | 163 | ten memories, see [`DtmfMemory`] |
//! | 164 | ten `EchoLink` memories, see [`echolink`](crate::types::echolink) |
//! | 961 | locks the DTMF keys while `[PTT]` is pressed; default off |
//!
//! To send digits, press `[PTT]` and then the number keys. To send a memory,
//! press `[PTT]`, then `[ENT]`, choose the memory and press `[ENT]` again.

use crate::error::ValidationError;

use super::settings::DtmfToneDuration;

/// One of the ten DTMF memories (Menu 163).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DtmfMemory {
    /// Number of the memory.
    pub slot: DtmfSlot,
    /// Its name.
    pub name: DtmfName,
    /// The digits that it sends.
    pub digits: DtmfDigits,
}

/// Number of a DTMF memory, 0 to 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DtmfSlot(u8);

impl DtmfSlot {
    /// Last memory.
    pub const MAX: u8 = 9;

    /// Number of memories.
    pub const COUNT: usize = 10;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::DtmfSlotOutOfRange`] above 9.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index <= Self::MAX {
            Ok(Self(index))
        } else {
            Err(ValidationError::DtmfSlotOutOfRange { index })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Name of a DTMF memory, up to 16 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct DtmfName(String);

impl DtmfName {
    /// Most bytes of a name.
    pub const MAX_LEN: usize = 16;

    /// Checks the length of a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::DtmfNameTooLong`] above 16 bytes.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        if text.len() <= Self::MAX_LEN {
            Ok(Self(text.to_owned()))
        } else {
            Err(ValidationError::DtmfNameTooLong { len: text.len() })
        }
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The digits of a DTMF memory: up to 16 of `0`-`9`, `A`-`D`, `*` and `#`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct DtmfDigits(String);

impl DtmfDigits {
    /// Most digits.
    pub const MAX_LEN: usize = 16;

    /// Checks a row of digits. Letters must be capitals.
    ///
    /// # Errors
    ///
    /// [`ValidationError::DtmfDigitsTooLong`] above 16 digits,
    /// [`ValidationError::InvalidDtmfDigit`] at the first other character.
    pub fn new(digits: &str) -> Result<Self, ValidationError> {
        if digits.len() > Self::MAX_LEN {
            return Err(ValidationError::DtmfDigitsTooLong { len: digits.len() });
        }
        if let Some((offset, value)) = digits.char_indices().find(|(_, c)| !is_valid_dtmf(*c)) {
            return Err(ValidationError::InvalidDtmfDigit { offset, value });
        }
        Ok(Self(digits.to_owned()))
    }

    /// The digits.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Number of digits.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no digits.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// DTMF settings as one value: Menus 160, 161 and 162.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DtmfSettings {
    /// Length of a tone (Menu 160).
    pub encode_speed: DtmfToneDuration,
    /// Length of a pause (Menu 161).
    pub pause_time: DtmfPause,
    /// Whether the radio goes on transmitting for 2 seconds after a DTMF key (Menu
    /// 162).
    pub tx_hold: bool,
    /// Whether DTMF is sent on a busy channel. The TH-D75 has no menu for it.
    pub tx_on_busy: bool,
}

impl DtmfSettings {
    /// The settings of a new radio: tones of 100 ms, pauses of 500 ms, no TX hold.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self {
            encode_speed: DtmfToneDuration::Ms100,
            pause_time: DtmfPause::Ms500,
            tx_hold: false,
            tx_on_busy: false,
        }
    }
}

/// Length of a pause in a dialed number (Menu 161, default 500 ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DtmfPause {
    /// 100 ms.
    Ms100,
    /// 250 ms.
    Ms250,
    /// 500 ms.
    Ms500,
    /// 750 ms.
    Ms750,
    /// 1000 ms.
    Ms1000,
    /// 1500 ms.
    Ms1500,
    /// 2000 ms.
    Ms2000,
}

impl DtmfPause {
    /// All lengths, in the order of their stored numbers 0 to 6.
    pub const ALL: [Self; 7] = [
        Self::Ms100,
        Self::Ms250,
        Self::Ms500,
        Self::Ms750,
        Self::Ms1000,
        Self::Ms1500,
        Self::Ms2000,
    ];
}

/// Whether DTMF has a tone for the character: `0`-`9`, `A`-`D`, `*` or `#`.
#[must_use]
pub const fn is_valid_dtmf(c: char) -> bool {
    matches!(c, '0'..='9' | 'A'..='D' | '*' | '#')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtmf_slot_valid_range() {
        for i in 0u8..=9 {
            assert!(DtmfSlot::new(i).is_ok());
        }
    }

    #[test]
    fn dtmf_slot_invalid() {
        assert!(matches!(
            DtmfSlot::new(10),
            Err(ValidationError::DtmfSlotOutOfRange { index: 10 })
        ));
    }

    #[test]
    fn dtmf_name_valid() -> Result<(), Box<dyn std::error::Error>> {
        let name = DtmfName::new("AUTOPAT")?;
        assert_eq!(name.as_str(), "AUTOPAT");
        Ok(())
    }

    #[test]
    fn dtmf_name_max_length() -> Result<(), Box<dyn std::error::Error>> {
        let name = DtmfName::new("1234567890ABCDEF")?;
        assert_eq!(name.as_str().len(), 16);
        Ok(())
    }

    #[test]
    fn dtmf_name_too_long() {
        assert!(matches!(
            DtmfName::new("1234567890ABCDEFG"),
            Err(ValidationError::DtmfNameTooLong { len: 17 })
        ));
    }

    #[test]
    fn dtmf_digits_valid() -> Result<(), Box<dyn std::error::Error>> {
        let digits = DtmfDigits::new("123A*#BD")?;
        assert_eq!(digits.as_str(), "123A*#BD");
        assert_eq!(digits.len(), 8);
        assert!(!digits.is_empty());
        Ok(())
    }

    #[test]
    fn dtmf_digits_empty() -> Result<(), Box<dyn std::error::Error>> {
        let digits = DtmfDigits::new("")?;
        assert!(digits.is_empty());
        Ok(())
    }

    #[test]
    fn dtmf_digits_all_valid_chars() {
        assert!(DtmfDigits::new("0123456789ABCD*#").is_ok());
    }

    #[test]
    fn dtmf_digits_invalid_char() {
        assert!(matches!(
            DtmfDigits::new("123E"),
            Err(ValidationError::InvalidDtmfDigit {
                offset: 3,
                value: 'E'
            })
        ));
    }

    #[test]
    fn dtmf_digits_lowercase_rejected() {
        assert!(matches!(
            DtmfDigits::new("123a"),
            Err(ValidationError::InvalidDtmfDigit {
                offset: 3,
                value: 'a'
            })
        ));
    }

    #[test]
    fn dtmf_digits_too_long() {
        assert!(matches!(
            DtmfDigits::new("01234567890123456"),
            Err(ValidationError::DtmfDigitsTooLong { len: 17 })
        ));
    }

    #[test]
    fn dtmf_settings_factory_default() {
        let settings = DtmfSettings::factory_default();
        assert_eq!(settings.encode_speed, DtmfToneDuration::Ms100);
        assert_eq!(settings.pause_time, DtmfPause::Ms500);
        assert!(!settings.tx_hold);
        assert!(!settings.tx_on_busy);
    }

    #[test]
    fn dtmf_speed_covers_all_three_menu_values() -> Result<(), Box<dyn std::error::Error>> {
        for (raw, speed, milliseconds) in [
            (0, DtmfToneDuration::Ms50, 50),
            (1, DtmfToneDuration::Ms100, 100),
            (2, DtmfToneDuration::Ms150, 150),
        ] {
            assert_eq!(DtmfToneDuration::try_from(raw)?, speed);
            assert_eq!(u8::from(speed), raw);
            assert_eq!(speed.as_milliseconds(), milliseconds);
        }
        assert!(DtmfToneDuration::try_from(3).is_err());
        Ok(())
    }

    #[test]
    fn is_valid_dtmf_chars() {
        for c in '0'..='9' {
            assert!(is_valid_dtmf(c));
        }
        for c in 'A'..='D' {
            assert!(is_valid_dtmf(c));
        }
        assert!(is_valid_dtmf('*'));
        assert!(is_valid_dtmf('#'));
    }

    #[test]
    fn is_invalid_dtmf_chars() {
        assert!(!is_valid_dtmf('E'));
        assert!(!is_valid_dtmf('a'));
        assert!(!is_valid_dtmf(' '));
        assert!(!is_valid_dtmf('@'));
    }
}
