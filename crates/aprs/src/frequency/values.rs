//! The checked values in the announcement of a frequency.

use std::fmt;

use checked_newtype::{checked_text_traits, checked_value_traits};

use super::FrequencyError;
use crate::units::Speed;

/// A frequency to 1 kHz: below 1 GHz, or in an amateur band above it.
///
/// Its text has ten characters. Above 1 GHz a letter stands for the hundreds of
/// megahertz:
///
/// | Letters | Megahertz |
/// |---|---|
/// | `A` | 1200 to 1299 |
/// | `B`, `C` | 2300 to 2499 |
/// | `D` | 3400 to 3499 |
/// | `E`, `F`, `G` | 5600 to 5899 |
/// | `H` to `L` | 10,100 to 10,599 |
/// | `M`, `N`, `O` | 24,000 to 24,299 |
///
/// ```
/// use aprs::frequency::VoiceFrequency;
///
/// let frequency = VoiceFrequency::from_kilohertz(146_520)?;
/// assert_eq!(frequency.hertz(), 146_520_000);
/// assert_eq!(frequency.to_string(), "146.520MHz");
/// assert_eq!(VoiceFrequency::from_kilohertz(1_296_000)?.to_string(), "A96.000MHz");
/// # Ok::<(), aprs::frequency::FrequencyError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoiceFrequency(u32);

impl VoiceFrequency {
    /// The hundreds of megahertz that the letters from `A` on stand for.
    const LETTERS: [u32; 15] = [
        12, 23, 24, 34, 56, 57, 58, 101, 102, 103, 104, 105, 240, 241, 242,
    ];

    /// Make a frequency of kilohertz.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Frequency`] for 0 and for a frequency from
    /// 1 GHz on that is in none of the bands in the table.
    pub fn from_kilohertz(kilohertz: u32) -> Result<Self, FrequencyError> {
        let hundreds = kilohertz / 100_000;
        if kilohertz > 0 && (hundreds < 10 || Self::LETTERS.contains(&hundreds)) {
            Ok(Self(kilohertz))
        } else {
            Err(FrequencyError::Frequency { kilohertz })
        }
    }

    /// Return the frequency in kilohertz.
    #[must_use]
    pub const fn kilohertz(self) -> u32 {
        self.0
    }

    /// Return the frequency in hertz.
    #[must_use]
    pub fn hertz(self) -> u64 {
        1000 * u64::from(self.0)
    }

    /// Read `FFF.FFF`, or `FFF.FF ` with a space for the last digit.
    pub(super) fn from_digits(text: [u8; 7]) -> Option<Self> {
        let [first, tens, ones, b'.', tenths, hundredths, last] = text else {
            return None;
        };
        let hundreds = match first {
            b'A'..=b'Z' => *Self::LETTERS.get(usize::from(first - b'A'))?,
            _ => char::from(first).to_digit(10)?,
        };
        let last = if last == b' ' { b'0' } else { last };
        let kilohertz = [tens, ones, tenths, hundredths, last]
            .into_iter()
            .try_fold(hundreds, |number, digit| {
                Some(10 * number + char::from(digit).to_digit(10)?)
            })?;
        Self::from_kilohertz(kilohertz).ok()
    }

    /// The seven characters `FFF.FFF`.
    pub(super) fn digits(self) -> String {
        let hundreds = self.0 / 100_000;
        let first = Self::LETTERS
            .into_iter()
            .zip('A'..='Z')
            .find(|(band, _)| *band == hundreds)
            .map_or_else(|| hundreds.to_string(), |(_, letter)| letter.to_string());
        format!("{first}{:02}.{:03}", self.0 / 1000 % 100, self.0 % 1000)
    }
}

/// Writes the ten characters `FFF.FFFMHz`.
impl fmt::Display for VoiceFrequency {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(&format!("{}MHz", self.digits()))
    }
}

/// A CTCSS tone, one of 50 from 67.0 to 254.1 Hz.
///
/// A text has the tone without its tenths: `107` is 107.2 Hz.
///
/// ```
/// use aprs::frequency::CtcssTone;
///
/// assert_eq!(CtcssTone::from_decihertz(1072)?.decihertz(), 1072);
/// assert!(CtcssTone::from_decihertz(1070).is_err());
/// # Ok::<(), aprs::frequency::FrequencyError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CtcssTone(u16);

impl CtcssTone {
    /// The tones in tenths of a hertz. No two have the same whole hertz.
    const ALL: [u16; 50] = [
        670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148,
        1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, 1713, 1738,
        1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, 2035, 2065, 2107, 2181, 2257, 2291, 2336,
        2418, 2503, 2541,
    ];

    /// Find the tone of so many tenths of a hertz.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Tone`] if there is none.
    pub fn from_decihertz(decihertz: u16) -> Result<Self, FrequencyError> {
        if Self::ALL.contains(&decihertz) {
            Ok(Self(decihertz))
        } else {
            Err(FrequencyError::Tone { decihertz })
        }
    }

    /// Return the tone in tenths of a hertz.
    #[must_use]
    pub const fn decihertz(self) -> u16 {
        self.0
    }

    /// Find the tone by its whole hertz.
    pub(super) fn from_hertz(hertz: u16) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|decihertz| decihertz / 10 == hertz)
            .map(Self)
    }
}

/// A DCS code: up to three digits from 0 to 7, as they are printed. `D023` is
/// 23.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DcsCode(u16);

impl DcsCode {
    /// Make a code. Radios have about a hundred of them, and this takes others
    /// too.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Code`] for 0, above 777 and for the digits 8
    /// and 9.
    pub const fn new(code: u16) -> Result<Self, FrequencyError> {
        if matches!(code, 1..=777) && code % 10 < 8 && code / 10 % 10 < 8 {
            Ok(Self(code))
        } else {
            Err(FrequencyError::Code { code })
        }
    }

    /// Return the code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }
}

checked_value_traits!(DcsCode, u16, code, FrequencyError);

/// How far a repeater listens from where it transmits: 10 to 9,990 kHz in steps
/// of 10 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeaterOffset(u32);

impl RepeaterOffset {
    /// Make an offset of kilohertz.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Offset`] unless `kilohertz` is 10 to 9,990 and
    /// a multiple of 10.
    pub const fn from_kilohertz(kilohertz: u32) -> Result<Self, FrequencyError> {
        if matches!(kilohertz, 10..=9990) && kilohertz.is_multiple_of(10) {
            Ok(Self(kilohertz))
        } else {
            Err(FrequencyError::Offset { kilohertz })
        }
    }

    /// Return the offset in kilohertz.
    #[must_use]
    pub const fn kilohertz(self) -> u32 {
        self.0
    }
}

/// How far a station reaches: 0 to 99 whole miles or kilometers.
///
/// ```
/// use aprs::frequency::NominalRange;
///
/// let range = NominalRange::from_miles(25)?;
/// assert_eq!(range.to_string(), "R25m");
/// assert_eq!(range.kilometers().round(), 40.0);
/// # Ok::<(), aprs::frequency::FrequencyError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NominalRange {
    distance: u8,
    unit: RangeUnit,
}

/// The unit in which a text has a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RangeUnit {
    Miles,
    Kilometers,
}

impl NominalRange {
    /// Make a range of miles.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Range`] above 99.
    pub const fn from_miles(miles: u8) -> Result<Self, FrequencyError> {
        Self::new(miles, RangeUnit::Miles)
    }

    /// Make a range of kilometers.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Range`] above 99.
    pub const fn from_kilometers(kilometers: u8) -> Result<Self, FrequencyError> {
        Self::new(kilometers, RangeUnit::Kilometers)
    }

    const fn new(distance: u8, unit: RangeUnit) -> Result<Self, FrequencyError> {
        if distance <= 99 {
            Ok(Self { distance, unit })
        } else {
            Err(FrequencyError::Range { distance })
        }
    }

    /// Return the range in miles.
    #[must_use]
    pub fn miles(self) -> f64 {
        match self.unit {
            RangeUnit::Miles => f64::from(self.distance),
            RangeUnit::Kilometers => f64::from(self.distance) / Speed::MPH_TO_KMH,
        }
    }

    /// Return the range in kilometers.
    #[must_use]
    pub fn kilometers(self) -> f64 {
        match self.unit {
            RangeUnit::Miles => f64::from(self.distance) * Speed::MPH_TO_KMH,
            RangeUnit::Kilometers => f64::from(self.distance),
        }
    }
}

/// Writes `R25m` for miles and `R25k` for kilometers.
impl fmt::Display for NominalRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unit = match self.unit {
            RangeUnit::Miles => 'm',
            RangeUnit::Kilometers => 'k',
        };
        formatter.pad(&format!("R{:02}{unit}", self.distance))
    }
}

/// The D-STAR repeater over which a station can be called: a callsign and the
/// letter of a module.
///
/// ```
/// use aprs::frequency::DStarRepeater;
///
/// let repeater: DStarRepeater = "W1AW B".parse()?;
/// assert_eq!(repeater.as_str(), "W1AW   B");
/// # Ok::<(), aprs::frequency::FrequencyError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DStarRepeater([u8; 8]);

impl DStarRepeater {
    /// Read a callsign and a module, with any number of blanks between them.
    ///
    /// # Errors
    ///
    /// Returns [`FrequencyError::Repeater`] unless the callsign has three to
    /// seven capital letters and digits, and the module is a capital letter.
    pub fn new(text: &str) -> Result<Self, FrequencyError> {
        match Self::read(text) {
            Some((repeater, "")) => Ok(repeater),
            _ => Err(FrequencyError::Repeater),
        }
    }

    /// Return the eight characters that D-STAR has for it: the callsign, filled
    /// up with blanks to seven, and the module.
    #[must_use]
    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.0).unwrap_or_default()
    }

    /// Read a repeater at the start of a text, and return what is behind it.
    pub(super) fn read(text: &str) -> Option<(Self, &str)> {
        let is_part = |byte: &u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
        // Behind a callsign of seven characters there is no blank.
        let length = text.bytes().take(7).take_while(is_part).count();
        let (callsign, rest) = text.split_at_checked(length)?;
        let (module, rest) = rest.trim_start_matches(' ').split_at_checked(1)?;
        if length < 3 || !module.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return None;
        }
        let mut characters = [b' '; 8];
        for (character, byte) in characters.iter_mut().zip(callsign.bytes()) {
            *character = byte;
        }
        for (character, byte) in characters.iter_mut().skip(7).zip(module.bytes()) {
            *character = byte;
        }
        Some((Self(characters), rest))
    }
}

checked_text_traits!(DStarRepeater, FrequencyError);
