//! Tones, codes and squelch: what a channel sends beside the voice, and what
//! opens its squelch.

use std::fmt;

use checked_newtype::{checked_integer_traits, checked_string_traits};
use kenwood_schema::{ctcss_decihertz, dcs_code};

use crate::error::{SettingName, ValidationError};

/// One of the 50 CTCSS tones of the radio.
///
/// ```
/// use kenwood_tmd750::types::ToneCode;
///
/// let tone = ToneCode::from_hz_str("88.5")?;
/// assert_eq!(tone.to_string(), "88.5 Hz");
/// assert_eq!(tone.as_raw(), 8);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// A command carries the place of the tone in
/// [`CTCSS_DECIHERTZ`](kenwood_schema::CTCSS_DECIHERTZ), `00` to `49`. The User
/// Manual numbers the tones from `01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToneCode {
    index: u8,
    decihertz: u16,
}

checked_integer_traits!(ToneCode, u8, as_raw, ValidationError);

impl ToneCode {
    /// The place of the last tone.
    pub const MAX: u8 = 49;

    /// The tone at this place.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        match ctcss_decihertz(index) {
            Some(decihertz) => Ok(Self { index, decihertz }),
            None => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ToneCode,
                value: index as u64,
                max: Self::MAX as u64,
            }),
        }
    }

    /// The tone with this frequency in hertz, such as `88.5`, `100.0` or `100`.
    ///
    /// The text has at most one digit after the point, and no unit.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::UnknownTone`] for another text, and for a
    /// frequency that is none of the tones.
    pub fn from_hz_str(text: &str) -> Result<Self, ValidationError> {
        let (hertz, tenth) = text.split_once('.').unwrap_or((text, "0"));
        let is_number = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_digit());
        Some(format!("{hertz}{tenth}"))
            .filter(|digits| tenth.len() == 1 && is_number(digits))
            .and_then(|digits| digits.parse().ok())
            .and_then(Self::from_decihertz)
            .ok_or_else(|| ValidationError::UnknownTone {
                text: text.to_owned(),
            })
    }

    /// The tone with this frequency in tenths of a hertz, or `None` when the radio
    /// does not have it.
    #[must_use]
    pub fn from_decihertz(decihertz: u16) -> Option<Self> {
        (0..=Self::MAX)
            .filter_map(|index| Self::new(index).ok())
            .find(|tone| tone.decihertz == decihertz)
    }

    /// The place of the tone, 0 to 49.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.index
    }

    /// The frequency in tenths of a hertz.
    #[must_use]
    pub const fn as_decihertz(self) -> u16 {
        self.decihertz
    }
}

/// 88.5 Hz, the tone of a new radio.
impl Default for ToneCode {
    fn default() -> Self {
        Self {
            index: 8,
            decihertz: 885,
        }
    }
}

impl fmt::Display for ToneCode {
    /// The frequency as the User Manual writes it, for example `88.5 Hz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}.{} Hz",
            self.decihertz / 10,
            self.decihertz % 10
        )
    }
}

/// One of the 104 DCS codes of the radio.
///
/// ```
/// use kenwood_tmd750::types::DcsCode;
///
/// let code = DcsCode::from_code_str("023")?;
/// assert_eq!(code.to_string(), "D023");
/// assert_eq!(code.as_raw(), 0);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// A command carries the place of the code in
/// [`DCS_CODES`](kenwood_schema::DCS_CODES), `000` to `103`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DcsCode {
    index: u8,
    code: u16,
}

checked_integer_traits!(DcsCode, u8, as_raw, ValidationError);

impl DcsCode {
    /// The place of the last code.
    pub const MAX: u8 = 103;

    /// The code at this place.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        match dcs_code(index) {
            Some(code) => Ok(Self { index, code }),
            None => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::DcsCode,
                value: index as u64,
                max: Self::MAX as u64,
            }),
        }
    }

    /// The code with these three digits, such as `023`. A `D` may stand before
    /// them.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::UnknownDcsCode`] for another text, and for digits
    /// that are none of the codes.
    pub fn from_code_str(text: &str) -> Result<Self, ValidationError> {
        let digits = text.strip_prefix('D').unwrap_or(text);
        Some(digits)
            .filter(|digits| digits.len() == 3)
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|digits| digits.parse().ok())
            .and_then(Self::from_code)
            .ok_or_else(|| ValidationError::UnknownDcsCode {
                text: text.to_owned(),
            })
    }

    /// The code with these digits, for example `23` for `D023`, or `None` when the
    /// radio does not have it.
    #[must_use]
    pub fn from_code(code: u16) -> Option<Self> {
        (0..=Self::MAX)
            .filter_map(|index| Self::new(index).ok())
            .find(|entry| entry.code == code)
    }

    /// The place of the code, 0 to 103.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.index
    }

    /// The digits of the code as a number, for example `23` for `D023`.
    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }
}

/// D023, the code of a new radio.
impl Default for DcsCode {
    fn default() -> Self {
        Self { index: 0, code: 23 }
    }
}

impl fmt::Display for DcsCode {
    /// The code as the User Manual writes it, for example `D023`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "D{:03}", self.code)
    }
}

/// Which tone or code a channel sends, and which one opens its squelch.
///
/// A command carries it as four flags, for tone, CTCSS, DCS and cross tone.
/// Only one of them can be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneMode {
    /// None. Every signal opens the squelch.
    Off,
    /// It sends the tone. Every signal opens the squelch.
    Tone,
    /// It sends the CTCSS tone, and only a signal with this tone opens the squelch.
    Ctcss,
    /// It sends the DCS code, and only a signal with this code opens the squelch.
    Dcs,
    /// It sends one and needs another to open the squelch, as [`CrossTone`] says.
    CrossTone,
}

impl ToneMode {
    /// Read the four flags of a command: tone, CTCSS, DCS, cross tone.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::MultipleToneModes`] when more than one is set.
    pub const fn from_flags(
        [tone, ctcss, dcs, cross_tone]: [bool; 4],
    ) -> Result<Self, ValidationError> {
        match (tone, ctcss, dcs, cross_tone) {
            (false, false, false, false) => Ok(Self::Off),
            (true, false, false, false) => Ok(Self::Tone),
            (false, true, false, false) => Ok(Self::Ctcss),
            (false, false, true, false) => Ok(Self::Dcs),
            (false, false, false, true) => Ok(Self::CrossTone),
            _ => Err(ValidationError::MultipleToneModes {
                tone,
                ctcss,
                dcs,
                cross_tone,
            }),
        }
    }

    /// The four flags for a command: tone, CTCSS, DCS, cross tone.
    #[must_use]
    pub const fn to_flags(self) -> [bool; 4] {
        match self {
            Self::Off => [false, false, false, false],
            Self::Tone => [true, false, false, false],
            Self::Ctcss => [false, true, false, false],
            Self::Dcs => [false, false, true, false],
            Self::CrossTone => [false, false, false, true],
        }
    }
}

impl fmt::Display for ToneMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Off => "off",
            Self::Tone => "Tone",
            Self::Ctcss => "CTCSS",
            Self::Dcs => "DCS",
            Self::CrossTone => "Cross Tone",
        })
    }
}

/// What a channel in [`ToneMode::CrossTone`] sends, and what opens its squelch.
///
/// The first part of a name is what it sends. The tone and the codes stand in
/// the record of the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrossTone {
    /// It sends the DCS code. Every signal opens the squelch (`D/O` on the panel).
    DcsOff = 0,
    /// It sends the tone. The DCS code opens the squelch (`T/D`).
    ToneDcs = 1,
    /// It sends the DCS code. The CTCSS tone opens the squelch (`D/C`).
    DcsCtcss = 2,
    /// It sends the tone. The CTCSS tone opens the squelch (`T/C`).
    ToneCtcss = 3,
}

impl CrossTone {
    /// All four, in the order of the radio's menu.
    pub const ALL: [Self; 4] = [Self::DcsOff, Self::ToneDcs, Self::DcsCtcss, Self::ToneCtcss];
}

impl fmt::Display for CrossTone {
    /// The name in the User Manual, for example `Tone/CTCSS`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::DcsOff => "DCS/Off",
            Self::ToneDcs => "Tone/DCS",
            Self::DcsCtcss => "DCS/CTCSS",
            Self::ToneCtcss => "Tone/CTCSS",
        })
    }
}

/// The cross tone in a channel record: a [`CrossTone`], or another digit that
/// the radio has reported.
///
/// Make it from a [`CrossTone`] with [`From`]. In DR mode the radio reports `9`
/// to `D` for a destination from its Reflector menu, and `8` for another one:
/// [`StoredChannel::cross_tone`](crate::types::StoredChannel) lists them. The
/// weather channels have [`ToneMode::CrossTone`] with `7`, whose meaning is
/// unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CrossToneField(u8);

checked_integer_traits!(CrossToneField, u8, as_raw, ValidationError);

impl CrossToneField {
    /// The highest value, the digit `F`.
    pub const MAX: u8 = 15;

    /// Check a value.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::CrossTone,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The value, 0 to 15.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }

    /// The [`CrossTone`], or `None` for a digit above `3`.
    #[must_use]
    pub const fn combination(self) -> Option<CrossTone> {
        match self.0 {
            0 => Some(CrossTone::DcsOff),
            1 => Some(CrossTone::ToneDcs),
            2 => Some(CrossTone::DcsCtcss),
            3 => Some(CrossTone::ToneCtcss),
            _ => None,
        }
    }

    /// The value as the digit that a command carries, `0` to `9` and `A` to `F`.
    #[must_use]
    pub const fn wire_char(self) -> char {
        match self.0 {
            raw @ 0..=9 => (b'0' + raw) as char,
            raw => (b'A' + raw - 10) as char,
        }
    }

    /// Read the digit of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidHexDigit`] for anything but one digit from
    /// `0` to `9` or `A` to `F`.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        let invalid = || ValidationError::InvalidHexDigit {
            text: text.to_owned(),
        };
        let mut chars = text.chars();
        let (Some(digit), None) = (chars.next(), chars.next()) else {
            return Err(invalid());
        };
        let raw = match digit {
            '0'..='9' => digit as u8 - b'0',
            'A'..='F' => digit as u8 - b'A' + 10,
            _ => return Err(invalid()),
        };
        Self::new(raw)
    }
}

impl From<CrossTone> for CrossToneField {
    fn from(combination: CrossTone) -> Self {
        Self(combination as u8)
    }
}

impl fmt::Display for CrossToneField {
    /// The name of the [`CrossTone`], or the digit when it has none.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.combination() {
            Some(combination) => combination.fmt(formatter),
            None => write!(formatter, "{}", self.wire_char()),
        }
    }
}

/// The digital squelch (Menu 620): which D-STAR calls open the squelch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigitalSquelch {
    /// Every call (`0`).
    Off = 0,
    /// Code squelch (`1`): calls with the same [`DigitalCode`].
    Code = 1,
    /// Callsign squelch (`2`): calls to the callsign of this radio. All eight
    /// characters have to be the same.
    Callsign = 2,
}

impl DigitalSquelch {
    /// The number that a command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for DigitalSquelch {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Code),
            2 => Ok(Self::Callsign),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::DigitalSquelch,
                value: u64::from(value),
                max: 2,
            }),
        }
    }
}

impl fmt::Display for DigitalSquelch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Off => "off",
            Self::Code => "code squelch",
            Self::Callsign => "callsign squelch",
        })
    }
}

/// The code for [`DigitalSquelch::Code`], 0 to 99 (Menu 621).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DigitalCode(u8);

checked_integer_traits!(DigitalCode, u8, as_raw, ValidationError);

impl DigitalCode {
    /// The highest code.
    pub const MAX: u8 = 99;

    /// Check a code.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::DigitalCode,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The code as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for DigitalCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:02}", self.0)
    }
}

/// The callsign that a D-STAR transmission is addressed to (URCALL), such as
/// `CQCQCQ`.
///
/// It has at most eight characters, and none when it is not set.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UrCallsign(String);

checked_string_traits!(UrCallsign, ValidationError);

impl UrCallsign {
    /// The greatest length.
    pub const MAX_LEN: usize = 8;

    /// Check a callsign. It may have capital letters, digits, spaces and `/`.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a text with more than
    /// eight characters or with others.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        Self::validate(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Read the callsign in a reply.
    ///
    /// The radio sends whatever it has stored, so this takes more than
    /// [`Self::new`], for example small letters.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a text with more than
    /// eight characters, a comma, or a character that is not printable ASCII.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        let printable = |byte: u8| (b' '..=b'~').contains(&byte) && byte != b',';
        if text.len() > Self::MAX_LEN || !text.bytes().all(printable) {
            return Err(ValidationError::InvalidCallsignText {
                text: text.to_owned(),
            });
        }
        Ok(Self(text.to_owned()))
    }

    fn validate(value: &str) -> Result<(), ValidationError> {
        let valid_byte = |byte: u8| {
            byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b' ' || byte == b'/'
        };
        if value.len() > Self::MAX_LEN || !value.bytes().all(valid_byte) {
            return Err(ValidationError::InvalidCallsignText {
                text: value.to_owned(),
            });
        }
        Ok(())
    }

    /// The callsign, with its spaces.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What the radio keeps when it is given this one: `CQCQCQ` for an empty
    /// one.
    pub(crate) fn kept(&self) -> Self {
        if self.0.is_empty() {
            Self::default()
        } else {
            self.clone()
        }
    }
}

/// `CQCQCQ`, which calls everybody.
impl Default for UrCallsign {
    fn default() -> Self {
        Self("CQCQCQ".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use kenwood_schema::{CTCSS_DECIHERTZ, DCS_CODES};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn every_tone_index_selects_its_table_entry() -> TestResult {
        for (index, decihertz) in (0..=ToneCode::MAX).zip(CTCSS_DECIHERTZ) {
            let tone = ToneCode::new(index)?;
            assert_eq!(tone.as_raw(), index, "index {index}");
            assert_eq!(tone.as_decihertz(), decihertz, "index {index}");
            assert_eq!(ToneCode::from_decihertz(decihertz), Some(tone), "{tone}");
        }
        assert_eq!(
            CTCSS_DECIHERTZ.len(),
            usize::from(ToneCode::MAX) + 1,
            "one index for each tone"
        );
        for absent in [0, 669, 2_542, 17_500] {
            assert_eq!(ToneCode::from_decihertz(absent), None, "{absent}");
        }
        assert!(
            matches!(
                ToneCode::new(50),
                Err(ValidationError::SettingOutOfRange {
                    setting: SettingName::ToneCode,
                    value: 50,
                    max: 49,
                })
            ),
            "50 is past the table"
        );
        Ok(())
    }

    #[test]
    fn tones_have_the_numbers_of_the_manual() -> TestResult {
        for (number, text) in [
            (1, "67.0 Hz"),
            (9, "88.5 Hz"),
            (13, "100.0 Hz"),
            (15, "107.2 Hz"),
            (16, "110.9 Hz"),
            (17, "114.8 Hz"),
            (26, "156.7 Hz"),
            (34, "179.9 Hz"),
            (44, "218.1 Hz"),
            (50, "254.1 Hz"),
        ] {
            let tone = ToneCode::new(number - 1)?;
            assert_eq!(tone.to_string(), text, "manual table number {number}");
        }
        Ok(())
    }

    #[test]
    fn a_tone_is_read_in_hertz() -> TestResult {
        for (index, decihertz) in (0..=ToneCode::MAX).zip(CTCSS_DECIHERTZ) {
            let text = format!("{}.{}", decihertz / 10, decihertz % 10);
            assert_eq!(ToneCode::from_hz_str(&text)?, ToneCode::new(index)?);
        }
        assert_eq!(ToneCode::from_hz_str("100")?, ToneCode::new(12)?);
        assert_eq!(ToneCode::default(), ToneCode::new(8)?);
        for text in [
            "", ".", "100.", ".5", "88", "88.50", "885", "88,5", "88.5 Hz", "+88.5", "100.1",
            "6553.7",
        ] {
            let refused = ToneCode::from_hz_str(text);
            assert!(
                matches!(&refused, Err(ValidationError::UnknownTone { text: named }) if named == text),
                "{text:?}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_dcs_code_is_read_with_its_three_digits() -> TestResult {
        for (index, digits) in (0..=DcsCode::MAX).zip(DCS_CODES) {
            let code = DcsCode::new(index)?;
            assert_eq!(DcsCode::from_code_str(&format!("{digits:03}"))?, code);
            assert_eq!(DcsCode::from_code_str(&code.to_string())?, code);
        }
        assert_eq!(DcsCode::default(), DcsCode::new(0)?);
        for text in [
            "", "D", "23", "0023", "024", "d023", "DD023", "D023N", "+23",
        ] {
            let refused = DcsCode::from_code_str(text);
            assert!(
                matches!(&refused, Err(ValidationError::UnknownDcsCode { text: named }) if named == text),
                "{text:?}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn every_dcs_index_selects_its_table_entry() -> TestResult {
        for (index, digits) in (0..=DcsCode::MAX).zip(DCS_CODES) {
            let code = DcsCode::new(index)?;
            assert_eq!(code.as_raw(), index, "index {index}");
            assert_eq!(code.code(), digits, "index {index}");
            assert_eq!(code.to_string(), format!("D{digits:03}"), "index {index}");
            assert_eq!(DcsCode::from_code(digits), Some(code), "{code}");
        }
        assert_eq!(
            DCS_CODES.len(),
            usize::from(DcsCode::MAX) + 1,
            "one index for each code"
        );
        assert_eq!(DcsCode::from_code(24), None, "D024 does not exist");
        assert!(
            matches!(
                DcsCode::new(104),
                Err(ValidationError::SettingOutOfRange {
                    setting: SettingName::DcsCode,
                    value: 104,
                    max: 103,
                })
            ),
            "104 is past the table"
        );
        Ok(())
    }

    #[test]
    fn tone_mode_is_one_hot() -> TestResult {
        assert_eq!(ToneMode::from_flags([false; 4])?, ToneMode::Off);
        assert_eq!(
            ToneMode::from_flags([false, true, false, false])?,
            ToneMode::Ctcss
        );
        for mode in [
            ToneMode::Off,
            ToneMode::Tone,
            ToneMode::Ctcss,
            ToneMode::Dcs,
            ToneMode::CrossTone,
        ] {
            assert_eq!(ToneMode::from_flags(mode.to_flags())?, mode);
        }
        let conflict = ToneMode::from_flags([true, true, false, false]);
        assert!(
            matches!(conflict, Err(ValidationError::MultipleToneModes { .. })),
            "{conflict:?}"
        );
        Ok(())
    }

    #[test]
    fn cross_tone_field_is_one_hex_digit() -> TestResult {
        assert_eq!(CrossToneField::from_wire_str("8")?.as_raw(), 8);
        assert_eq!(CrossToneField::from_wire_str("F")?.wire_char(), 'F');
        for text in ["", "10", "a", "G"] {
            assert!(CrossToneField::from_wire_str(text).is_err(), "{text:?}");
        }
        assert!(CrossToneField::new(16).is_err());
        Ok(())
    }

    #[test]
    fn the_first_four_cross_tone_digits_have_the_names_of_the_manual() -> TestResult {
        let names = ["DCS/Off", "Tone/DCS", "DCS/CTCSS", "Tone/CTCSS"];
        for (raw, (combination, name)) in (0..).zip(CrossTone::ALL.into_iter().zip(names)) {
            let field = CrossToneField::new(raw)?;
            assert_eq!(field, CrossToneField::from(combination), "{name}");
            assert_eq!(field.combination(), Some(combination), "{name}");
            assert_eq!(field.to_string(), name);
        }
        for raw in 4..=CrossToneField::MAX {
            let field = CrossToneField::new(raw)?;
            assert_eq!(field.combination(), None, "digit {raw}");
            assert_eq!(field.to_string(), field.wire_char().to_string());
        }
        Ok(())
    }

    #[test]
    fn digital_squelch_code_and_callsign_domains() -> TestResult {
        assert_eq!(DigitalSquelch::try_from(2)?, DigitalSquelch::Callsign);
        assert!(DigitalSquelch::try_from(3).is_err());
        assert_eq!(DigitalCode::new(99)?.to_string(), "99");
        assert!(DigitalCode::new(100).is_err());
        assert_eq!(UrCallsign::new("CQCQCQ")?.as_str(), "CQCQCQ");
        assert_eq!(UrCallsign::new("")?.as_str(), "");
        assert_eq!(UrCallsign::new("W1AW  /A")?.to_string(), "W1AW  /A");
        assert_eq!(UrCallsign::new("")?.kept().as_str(), "CQCQCQ");
        assert_eq!(UrCallsign::new(" W1AW")?.kept().as_str(), " W1AW");
        for text in ["W1AW     ", "w1aw", "W1AW,", "W1AW\r"] {
            assert!(UrCallsign::new(text).is_err(), "{text:?}");
        }
        assert_eq!(UrCallsign::from_wire_str("w1aw-9~")?.as_str(), "w1aw-9~");
        assert_eq!(UrCallsign::from_wire_str("")?.as_str(), "");
        for text in ["w1aw     ", "W1AW,", "W1AW\r", "W1AW\u{e4}"] {
            assert!(UrCallsign::from_wire_str(text).is_err(), "{text:?}");
        }
        Ok(())
    }
}
