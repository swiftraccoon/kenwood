//! Tones and codes that open a repeater or a squelch.
//!
//! [`ToneMode`] says what a channel uses; [`ToneCode`], [`CtcssCode`] and
//! [`DcsCode`] choose the tone or code by its index in the tables of
//! [`kenwood_schema`].
//!
//! - Each VFO, memory channel and call channel has its own tone. A change in
//!   memory or call mode is lost unless it is stored.
//! - `[TONE]` goes through the modes. With the APRS voice alert, it also
//!   switches the voice alert on.
//! - `[F]`, then `[TONE]` pressed and held, finds the tone or code of a
//!   received signal.
//! - A tone does not make a conversation private: it only keeps other signals
//!   from being heard.

use std::fmt;

use checked_newtype::checked_integer_traits;
use kenwood_schema::{ctcss_decihertz, dcs_code};

use crate::error::ValidationError;

/// A tone that a channel transmits, selected by its index.
///
/// Indexes 0 to 49 are the CTCSS tones of
/// [`CTCSS_DECIHERTZ`](kenwood_schema::CTCSS_DECIHERTZ). Index 50 is the
/// 1750 Hz tone burst that opens repeaters in Europe. The burst is not a CTCSS
/// tone: the radio can send it but not wait for it, so [`CtcssCode`] refuses
/// it.
///
/// ```
/// use kenwood_thd75::types::ToneCode;
///
/// let tone = ToneCode::from_decihertz(885).ok_or("not a tone of the radio")?;
/// assert_eq!(tone.as_raw(), 8);
/// assert_eq!(tone.to_string(), "88.5 Hz");
/// # Ok::<(), &str>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToneCode {
    index: u8,
    decihertz: u16,
}

checked_integer_traits!(ToneCode, u8, as_raw, ValidationError);

impl ToneCode {
    /// Highest index, which selects the 1750 Hz tone burst.
    pub const MAX: u8 = 50;

    /// The 100.0 Hz tone.
    pub const TONE_100HZ: Self = Self {
        index: 12,
        decihertz: 1_000,
    };

    /// The 1750 Hz tone burst.
    pub const TONE_1750HZ: Self = Self {
        index: Self::MAX,
        decihertz: 17_500,
    };

    /// Checks an index.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        match (ctcss_decihertz(index), index) {
            (Some(decihertz), _) => Ok(Self { index, decihertz }),
            (None, Self::MAX) => Ok(Self::TONE_1750HZ),
            (None, _) => Err(ValidationError::SettingOutOfRange {
                name: "tone code",
                value: index,
                detail: "must be 0-50 (0-49 CTCSS tones, 50 = 1750 Hz tone burst)",
            }),
        }
    }

    /// The tone with this frequency in tenths of a hertz; `None` when the
    /// radio does not have it.
    #[must_use]
    pub fn from_decihertz(decihertz: u16) -> Option<Self> {
        (0..=Self::MAX)
            .filter_map(|index| Self::new(index).ok())
            .find(|tone| tone.decihertz == decihertz)
    }

    /// The index.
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

impl fmt::Display for ToneCode {
    /// Writes the frequency, for example `88.5 Hz`; the tone burst is
    /// `1750 Hz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self == Self::TONE_1750HZ {
            return formatter.write_str("1750 Hz");
        }
        write!(
            formatter,
            "{}.{} Hz",
            self.decihertz / 10,
            self.decihertz % 10
        )
    }
}

/// One of the 50 CTCSS tones, selected by its index in
/// [`CTCSS_DECIHERTZ`](kenwood_schema::CTCSS_DECIHERTZ).
///
/// The receiver can wait for these tones. A [`ToneCode`] has the same indexes
/// and also the 1750 Hz burst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CtcssCode(ToneCode);

checked_integer_traits!(CtcssCode, u8, as_raw, ValidationError);

impl CtcssCode {
    /// Highest index.
    pub const MAX: u8 = 49;

    /// The 100.0 Hz tone, the factory choice of Menu 593.
    pub const TONE_100HZ: Self = Self(ToneCode::TONE_100HZ);

    /// Checks an index.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        match ctcss_decihertz(index) {
            Some(decihertz) => Ok(Self(ToneCode { index, decihertz })),
            None => Err(ValidationError::SettingOutOfRange {
                name: "CTCSS code index",
                value: index,
                detail: "must be 0-49",
            }),
        }
    }

    /// The index.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0.as_raw()
    }

    /// The frequency in tenths of a hertz.
    #[must_use]
    pub const fn as_decihertz(self) -> u16 {
        self.0.as_decihertz()
    }
}

impl From<CtcssCode> for ToneCode {
    fn from(code: CtcssCode) -> Self {
        code.0
    }
}

impl TryFrom<ToneCode> for CtcssCode {
    type Error = ValidationError;

    /// Refuses [`ToneCode::TONE_1750HZ`] with the error of [`CtcssCode::new`].
    fn try_from(code: ToneCode) -> Result<Self, Self::Error> {
        Self::new(code.as_raw())
    }
}

impl fmt::Display for CtcssCode {
    /// Writes the frequency, for example `88.5 Hz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A DCS code, selected by its index in
/// [`DCS_CODES`](kenwood_schema::DCS_CODES).
///
/// ```
/// use kenwood_thd75::types::DcsCode;
///
/// let code = DcsCode::from_code(23).ok_or("not a DCS code")?;
/// assert_eq!(code.as_raw(), 0);
/// assert_eq!(code.to_string(), "D023");
/// # Ok::<(), &str>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DcsCode {
    index: u8,
    code: u16,
}

checked_integer_traits!(DcsCode, u8, as_raw, ValidationError);

impl DcsCode {
    /// Highest index.
    pub const MAX: u8 = 103;

    /// Checks an index.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        match dcs_code(index) {
            Some(code) => Ok(Self { index, code }),
            None => Err(ValidationError::SettingOutOfRange {
                name: "DCS code index",
                value: index,
                detail: "must be 0-103",
            }),
        }
    }

    /// The code that is printed with these digits, for example `23` for
    /// `D023`; `None` when there is no such code.
    #[must_use]
    pub fn from_code(code: u16) -> Option<Self> {
        (0..=Self::MAX)
            .filter_map(|index| Self::new(index).ok())
            .find(|entry| entry.code == code)
    }

    /// The index.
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

impl fmt::Display for DcsCode {
    /// Writes the code with the letter D and three digits, for example `D023`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "D{:03}", self.code)
    }
}

/// Which tones a channel sends and waits for. Only one mode works at a time.
///
/// The memory has one bit for each mode (byte `0x0A` of a channel), the
/// commands `FO` and `ME` have one field for each.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneMode {
    /// None. Stored number 0.
    Off = 0,
    /// It sends a tone and hears all signals. Stored number 8.
    Tone = 8,
    /// It sends a CTCSS tone and waits for the same one. Stored number 4.
    Ctcss = 4,
    /// It sends a DCS code and waits for the same one. Stored number 2.
    Dcs = 2,
    /// It sends and waits for different ones, see
    /// [`CrossToneType`](crate::types::CrossToneType). Stored number 1.
    CrossTone = 1,
}

impl ToneMode {
    /// Number of modes.
    pub const COUNT: u8 = 5;

    /// All modes, in the order in which `[TONE]` goes through them.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Off,
        Self::Tone,
        Self::Ctcss,
        Self::Dcs,
        Self::CrossTone,
    ];
}

impl fmt::Display for ToneMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("Off"),
            Self::Tone => f.write_str("Tone"),
            Self::Ctcss => f.write_str("CTCSS"),
            Self::Dcs => f.write_str("DCS"),
            Self::CrossTone => f.write_str("Cross Tone"),
        }
    }
}

impl TryFrom<u8> for ToneMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::CrossTone),
            2 => Ok(Self::Dcs),
            4 => Ok(Self::Ctcss),
            8 => Ok(Self::Tone),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "tone mode",
                value,
                detail: "expected one-hot 0, 1, 2, 4, or 8",
            }),
        }
    }
}

impl From<ToneMode> for u8 {
    fn from(mode: ToneMode) -> Self {
        mode as Self
    }
}

#[cfg(test)]
mod tests {
    use kenwood_schema::{CTCSS_DECIHERTZ, DCS_CODES};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn every_ctcss_index_selects_its_table_entry() -> TestResult {
        for (index, decihertz) in (0..=CtcssCode::MAX).zip(CTCSS_DECIHERTZ) {
            let ctcss = CtcssCode::new(index)?;
            let tone = ToneCode::new(index)?;
            assert_eq!(ctcss.as_raw(), index, "CTCSS index {index}");
            assert_eq!(ctcss.as_decihertz(), decihertz, "CTCSS index {index}");
            assert_eq!(tone.as_raw(), index, "tone index {index}");
            assert_eq!(tone.as_decihertz(), decihertz, "tone index {index}");
            assert_eq!(ToneCode::from(ctcss), tone, "index {index}");
            assert_eq!(CtcssCode::try_from(tone)?, ctcss, "index {index}");
        }
        assert_eq!(
            CTCSS_DECIHERTZ.len(),
            usize::from(CtcssCode::MAX) + 1,
            "one index for each tone"
        );
        Ok(())
    }

    #[test]
    fn only_the_transmitted_tone_has_the_burst() -> TestResult {
        let burst = ToneCode::new(ToneCode::MAX)?;
        assert_eq!(burst, ToneCode::TONE_1750HZ, "the highest index");
        assert_eq!(burst.as_decihertz(), 17_500, "frequency");
        for refused in [CtcssCode::new(ToneCode::MAX), CtcssCode::try_from(burst)] {
            assert!(
                matches!(
                    refused,
                    Err(ValidationError::SettingOutOfRange {
                        name: "CTCSS code index",
                        value: ToneCode::MAX,
                        ..
                    })
                ),
                "the receiver has no tone burst: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn tones_print_their_frequency() -> TestResult {
        for (index, text) in [(0, "67.0 Hz"), (12, "100.0 Hz"), (49, "254.1 Hz")] {
            assert_eq!(ToneCode::new(index)?.to_string(), text, "tone {index}");
            assert_eq!(CtcssCode::new(index)?.to_string(), text, "CTCSS {index}");
        }
        assert_eq!(ToneCode::TONE_1750HZ.to_string(), "1750 Hz", "the burst");
        Ok(())
    }

    #[test]
    fn tones_are_found_by_their_frequency() -> TestResult {
        for index in 0..=ToneCode::MAX {
            let tone = ToneCode::new(index)?;
            assert_eq!(
                ToneCode::from_decihertz(tone.as_decihertz()),
                Some(tone),
                "tone {index}"
            );
        }
        for absent in [0, 669, 671, 2_542, 17_499, u16::MAX] {
            assert_eq!(ToneCode::from_decihertz(absent), None, "{absent}");
        }
        assert_eq!(
            ToneCode::from_decihertz(1_000),
            Some(ToneCode::TONE_100HZ),
            "the named tone is the table entry"
        );
        Ok(())
    }

    #[test]
    fn every_dcs_index_selects_its_table_entry() -> TestResult {
        for (index, digits) in (0..=DcsCode::MAX).zip(DCS_CODES) {
            let code = DcsCode::new(index)?;
            assert_eq!(code.as_raw(), index, "index {index}");
            assert_eq!(code.code(), digits, "index {index}");
            assert_eq!(code.to_string(), format!("D{digits:03}"), "index {index}");
            assert_eq!(DcsCode::from_code(digits), Some(code), "D{digits:03}");
        }
        assert_eq!(
            DCS_CODES.len(),
            usize::from(DcsCode::MAX) + 1,
            "one index for each code"
        );
        for absent in [0, 24, 755, 999] {
            assert_eq!(DcsCode::from_code(absent), None, "{absent}");
        }
        Ok(())
    }

    #[test]
    fn indexes_past_the_tables_are_refused() {
        for index in ToneCode::MAX + 1..=u8::MAX {
            assert!(ToneCode::new(index).is_err(), "tone {index}");
            assert!(CtcssCode::new(index).is_err(), "CTCSS {index}");
        }
        for index in DcsCode::MAX + 1..=u8::MAX {
            assert!(DcsCode::new(index).is_err(), "DCS {index}");
        }
    }

    #[test]
    fn tone_mode_valid_range() -> TestResult {
        assert_eq!(ToneMode::ALL.map(u8::from), [0, 8, 4, 2, 1]);
        for expected in ToneMode::ALL {
            let raw = u8::from(expected);
            let actual = ToneMode::try_from(raw)?;
            assert_eq!(actual, expected, "ToneMode round-trip failed at {raw}");
        }
        Ok(())
    }

    #[test]
    fn tone_mode_invalid() {
        for raw in [3, 5, 6, 7, 9, 15, 255] {
            assert!(ToneMode::try_from(raw).is_err(), "{raw} is not one-hot");
        }
    }
}
