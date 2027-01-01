//! Values in packets: speeds, courses, symbols, message IDs, temperatures and
//! the names of programs.

use core::{fmt, num::NonZeroU16};

use ax25_codec::Callsign;
use checked_newtype::{
    checked_integer_traits, checked_string_traits, checked_text_traits, checked_value_traits,
    finite_float_traits, forward_formats,
};
use thiserror::Error;

use crate::error::AprsError;

/// What is wrong with a [`Speed`] or [`MiceSpeed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SpeedError {
    /// It is infinite or no number.
    #[error("speed must be finite")]
    NonFinite,
    /// It is negative.
    #[error("speed must be non-negative")]
    Negative,
    /// It is infinite in kilometers per hour.
    #[error("speed conversion exceeds the finite kilometer-per-hour range")]
    ConversionOverflow,
    /// It is above 799 knots, the most that a Mic-E report can have.
    #[error("Mic-E speed must be 0..=799 knots (got {knots})")]
    MiceOutOfRange {
        /// The speed.
        knots: u16,
    },
}

/// What is wrong with a [`Heading`] or [`Course`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CourseError {
    /// It is infinite or no number.
    #[error("heading must be finite")]
    NonFinite,
    /// It is not 0 to 360 degrees.
    #[error("heading or course must be 0..=360 degrees")]
    OutOfRange,
}

/// What is wrong with a [`MessageId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MessageIdError {
    /// It is empty or longer than five bytes.
    #[error("message identifier must contain 1..=5 bytes (got {bytes})")]
    Length {
        /// How many bytes it has.
        bytes: usize,
    },
    /// A byte is no ASCII letter or digit.
    #[error("message identifier byte {byte:#04X} at index {index} is not ASCII alphanumeric")]
    InvalidByte {
        /// Where the byte is, counted from 0.
        index: usize,
        /// The byte.
        byte: u8,
    },
}

/// What is wrong with a temperature in [`Fahrenheit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TemperatureError {
    /// It is not -99 to 999 degrees.
    #[error("temperature must be -99..=999 degrees Fahrenheit (got {value})")]
    OutOfRange {
        /// The temperature.
        value: i16,
    },
}

/// What is wrong with the table of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SymbolTableError {
    /// The byte is not `/`, `\`, a digit or an uppercase letter.
    #[error("invalid symbol-table selector {byte:#04X}")]
    InvalidSelector {
        /// The byte.
        byte: u8,
    },
    /// An overlay is no digit and no uppercase letter.
    #[error("invalid symbol overlay {byte:#04X}")]
    InvalidOverlay {
        /// The byte.
        byte: u8,
    },
    /// A compressed position has a digit as overlay, which is written as a
    /// letter from `a` to `j` there.
    #[error("compressed numeric overlay {byte:#04X} must encode as a..=j")]
    CompressedNumericOverlay {
        /// The digit.
        byte: u8,
    },
    /// The character is not ASCII.
    #[error("symbol-table selector {character:?} is not ASCII")]
    NonAscii {
        /// The character.
        character: char,
    },
}

/// What is wrong with the code of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SymbolError {
    /// The byte is not `!` to `~`.
    #[error("symbol code must be 0x21..=0x7E (got {byte:#04X})")]
    InvalidCode {
        /// The byte.
        byte: u8,
    },
    /// The character is not ASCII.
    #[error("symbol code {character:?} is not ASCII")]
    NonAscii {
        /// The character.
        character: char,
    },
}

/// A speed over ground, zero or more. Its text form is the number of kilometers
/// per hour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speed(f64);

impl Speed {
    /// The kilometers per hour in a knot.
    pub const KNOTS_TO_KMH: f64 = 1.852;
    /// The kilometers per hour in a mile per hour.
    pub const MPH_TO_KMH: f64 = 1.609_344;

    /// Make a speed of kilometers per hour.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSpeed`] for a number that is negative or
    /// infinite, and for NaN.
    pub fn from_kmh(kmh: f64) -> Result<Self, AprsError> {
        Self::validate_measurement(kmh)?;
        Ok(Self(kmh))
    }

    /// Make a speed of knots.
    ///
    /// # Errors
    ///
    /// As [`Self::from_kmh`].
    pub fn from_knots(knots: f64) -> Result<Self, AprsError> {
        Self::validate_measurement(knots)?;
        Self::from_converted_kmh(knots * Self::KNOTS_TO_KMH)
    }

    /// Make a speed of miles per hour.
    ///
    /// # Errors
    ///
    /// As [`Self::from_kmh`].
    pub fn from_mph(mph: f64) -> Result<Self, AprsError> {
        Self::validate_measurement(mph)?;
        Self::from_converted_kmh(mph * Self::MPH_TO_KMH)
    }

    const fn from_converted_kmh(kmh: f64) -> Result<Self, AprsError> {
        if !kmh.is_finite() {
            return Err(AprsError::InvalidSpeed(SpeedError::ConversionOverflow));
        }
        Ok(Self(kmh))
    }

    fn validate_measurement(value: f64) -> Result<(), AprsError> {
        if !value.is_finite() {
            return Err(AprsError::InvalidSpeed(SpeedError::NonFinite));
        }
        if value < 0.0 {
            return Err(AprsError::InvalidSpeed(SpeedError::Negative));
        }
        Ok(())
    }

    /// Return the speed in kilometers per hour.
    #[must_use]
    pub const fn as_kmh(self) -> f64 {
        self.0
    }

    /// Return the speed in knots.
    #[must_use]
    pub fn as_knots(self) -> f64 {
        self.0 / Self::KNOTS_TO_KMH
    }

    /// Return the speed in miles per hour.
    #[must_use]
    pub fn as_mph(self) -> f64 {
        self.0 / Self::MPH_TO_KMH
    }
}

/// The speed in a Mic-E report: whole knots, 0 to 799.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MiceSpeed(u16);

impl MiceSpeed {
    /// The highest speed in knots.
    pub const MAX_KNOTS: u16 = 799;

    /// Make a speed of knots.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSpeed`] above 799.
    pub const fn new(knots: u16) -> Result<Self, AprsError> {
        if knots > Self::MAX_KNOTS {
            return Err(AprsError::InvalidSpeed(SpeedError::MiceOutOfRange {
                knots,
            }));
        }
        Ok(Self(knots))
    }

    /// Return the speed in knots.
    #[must_use]
    pub const fn as_knots(self) -> u16 {
        self.0
    }
}

/// Where a station moves to, in degrees from true north with their fractions,
/// 0 to 360, as a GPS receiver gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heading(f64);

impl Heading {
    /// Make a heading of degrees.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidCourse`] unless `degrees` is 0 to 360.
    pub fn new(degrees: f64) -> Result<Self, AprsError> {
        if !degrees.is_finite() {
            return Err(AprsError::InvalidCourse(CourseError::NonFinite));
        }
        if !(0.0..=360.0).contains(&degrees) {
            return Err(AprsError::InvalidCourse(CourseError::OutOfRange));
        }
        Ok(Self(degrees))
    }

    /// Return the heading in degrees.
    #[must_use]
    pub const fn as_degrees(self) -> f64 {
        self.0
    }
}

/// The course in a packet: whole degrees from true north, 0 to 360. North is
/// 360. In a packet, 0 means that the course is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Course(u16);

impl Course {
    /// The greatest number of degrees.
    pub const MAX: u16 = 360;

    /// Make a course of degrees.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidCourse`] above 360.
    pub const fn new(degrees: u16) -> Result<Self, AprsError> {
        if degrees <= Self::MAX {
            Ok(Self(degrees))
        } else {
            Err(AprsError::InvalidCourse(CourseError::OutOfRange))
        }
    }

    /// Return the course in degrees.
    #[must_use]
    pub const fn as_degrees(self) -> u16 {
        self.0
    }
}

/// The ID of a message: one to five ASCII letters and digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(String);

impl MessageId {
    /// The most characters that an ID can have.
    pub const MAX_LEN: usize = 5;

    /// Make an ID.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidMessageId`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(text: &str) -> Result<(), AprsError> {
        if text.is_empty() || text.len() > Self::MAX_LEN {
            return Err(AprsError::InvalidMessageId(MessageIdError::Length {
                bytes: text.len(),
            }));
        }
        if let Some((index, byte)) = text
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_alphanumeric())
        {
            return Err(AprsError::InvalidMessageId(MessageIdError::InvalidByte {
                index,
                byte,
            }));
        }
        Ok(())
    }

    /// Make an ID of the decimal digits of a number.
    #[must_use]
    pub fn from_sequence_number(sequence: NonZeroU16) -> Self {
        Self(sequence.to_string())
    }

    /// Return the ID as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The table of a symbol, its first character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolTable {
    /// `/`: the primary table, with the most common symbols.
    Primary,
    /// `\`: the alternate table.
    Alternate,
    /// A digit or an uppercase letter: the alternate table, with this character
    /// on top of the symbol.
    Overlay(SymbolOverlay),
}

/// The character on top of a symbol, a digit or an uppercase letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolOverlay(u8);

impl SymbolOverlay {
    /// Make an overlay of a digit or an uppercase letter.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSymbolTable`] for any other byte.
    pub const fn new(byte: u8) -> Result<Self, AprsError> {
        match byte {
            b'0'..=b'9' | b'A'..=b'Z' => Ok(Self(byte)),
            _ => Err(AprsError::InvalidSymbolTable(
                SymbolTableError::InvalidOverlay { byte },
            )),
        }
    }

    /// Return the character.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(SymbolOverlay, u8, as_byte, AprsError);

impl SymbolTable {
    /// Return the character of the table.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Primary => b'/',
            Self::Alternate => b'\\',
            Self::Overlay(overlay) => overlay.as_byte(),
        }
    }

    /// Return the character of the table in a compressed position, which has the
    /// letters `a` to `j` for the digits.
    #[must_use]
    pub const fn compressed_byte(self) -> u8 {
        match self {
            Self::Overlay(SymbolOverlay(byte @ b'0'..=b'9')) => b'a' + byte - b'0',
            _ => self.as_byte(),
        }
    }

    /// Make a table of its character in a compressed position.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSymbolTable`] for any byte but `/`, `\`, a
    /// letter from `a` to `j` and an uppercase letter.
    pub fn from_compressed_byte(byte: u8) -> Result<Self, AprsError> {
        match byte {
            b'a'..=b'j' => Ok(Self::Overlay(SymbolOverlay(b'0' + byte - b'a'))),
            b'0'..=b'9' => Err(AprsError::InvalidSymbolTable(
                SymbolTableError::CompressedNumericOverlay { byte },
            )),
            _ => Self::try_from(byte),
        }
    }
}

/// The symbol that a map shows for a station, object or item: a table and a
/// code. `/>` is a car.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsSymbol {
    table: SymbolTable,
    code: u8,
}

impl AprsSymbol {
    /// A car, `/>`.
    pub const CAR: Self = Self {
        table: SymbolTable::Primary,
        code: b'>',
    };
    /// A house, `/-`.
    pub const HOUSE: Self = Self {
        table: SymbolTable::Primary,
        code: b'-',
    };
    /// A weather station, `/_`.
    pub const WEATHER: Self = Self {
        table: SymbolTable::Primary,
        code: b'_',
    };

    /// Make a symbol of its table and code.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSymbol`] unless `code` is `!` to `~`.
    pub const fn new(table: SymbolTable, code: u8) -> Result<Self, AprsError> {
        if code < b'!' || code > b'~' {
            return Err(AprsError::InvalidSymbol(SymbolError::InvalidCode {
                byte: code,
            }));
        }
        Ok(Self { table, code })
    }

    /// Make a symbol of its two characters.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSymbolTable`] or
    /// [`AprsError::InvalidSymbol`] for a character that cannot be the table or
    /// the code.
    pub fn from_chars(table: char, code: char) -> Result<Self, AprsError> {
        if !table.is_ascii() {
            return Err(AprsError::InvalidSymbolTable(SymbolTableError::NonAscii {
                character: table,
            }));
        }
        if !code.is_ascii() {
            return Err(AprsError::InvalidSymbol(SymbolError::NonAscii {
                character: code,
            }));
        }
        let table = SymbolTable::try_from(table as u8)?;
        Self::new(table, code as u8)
    }

    /// Return the symbol with the same code in another table.
    #[must_use]
    pub const fn in_table(self, table: SymbolTable) -> Self {
        Self { table, ..self }
    }

    /// Whether this is the symbol of a weather station (`_`), in any table.
    pub(crate) const fn is_weather_station(self) -> bool {
        self.code == Self::WEATHER.code
    }

    /// Return the table.
    #[must_use]
    pub const fn table(self) -> SymbolTable {
        self.table
    }

    /// Return the character of the table as a byte.
    #[must_use]
    pub const fn table_byte(self) -> u8 {
        self.table.as_byte()
    }

    /// Return the code as a byte.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.code
    }

    /// Return the character of the table.
    #[must_use]
    pub const fn table_char(self) -> char {
        self.table.as_byte() as char
    }

    /// Return the code as a character.
    #[must_use]
    pub const fn code_char(self) -> char {
        self.code as char
    }
}

/// A temperature in whole degrees Fahrenheit, -99 to 999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fahrenheit(i16);

impl Fahrenheit {
    /// The lowest temperature.
    pub const MIN: i16 = -99;
    /// The highest temperature.
    pub const MAX: i16 = 999;

    /// Make a temperature.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTemperature`] below -99 and above 999.
    pub const fn new(f: i16) -> Result<Self, AprsError> {
        if f < Self::MIN || f > Self::MAX {
            return Err(AprsError::InvalidTemperature(
                TemperatureError::OutOfRange { value: f },
            ));
        }
        Ok(Self(f))
    }

    /// Return the degrees.
    #[must_use]
    pub const fn get(self) -> i16 {
        self.0
    }
}

/// The name of the program or device that sends a packet, which stands in the
/// place of its destination: `AP` and up to four letters and digits.
///
/// The names are registered. `APZ` with up to three more characters is free for
/// experiments.
#[doc(alias = "UNPROTOCOL")]
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tocall(Callsign);

impl Tocall {
    /// The most characters that a name can have.
    pub const MAX_LEN: usize = 6;

    /// Make a name of one to six uppercase letters and digits. Whether it is
    /// registered or begins with `AP` is not checked.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTocall`] for a text that is no callsign.
    pub fn new(value: &str) -> Result<Self, AprsError> {
        Callsign::new(value)
            .map(Self)
            .map_err(AprsError::InvalidTocall)
    }

    /// Return the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

checked_value_traits!(Heading, f64, as_degrees, AprsError);

finite_float_traits!(Speed, as_kmh);
finite_float_traits!(Heading, as_degrees);

forward_formats!(Speed, as_kmh: Display, LowerExp, UpperExp);
forward_formats!(Heading, as_degrees: Display, LowerExp, UpperExp);

checked_integer_traits!(MiceSpeed, u16, as_knots, AprsError);
checked_integer_traits!(Course, u16, as_degrees, AprsError);
checked_integer_traits!(Fahrenheit, i16, get, AprsError);

forward_formats!(MiceSpeed, as_knots: Display);
forward_formats!(Course, as_degrees: Display);
forward_formats!(Fahrenheit, get: Display);

checked_string_traits!(MessageId, AprsError);
checked_text_traits!(Tocall, AprsError);

impl TryFrom<String> for Tocall {
    type Error = AprsError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Callsign::try_from(value)
            .map(Self)
            .map_err(AprsError::InvalidTocall)
    }
}

impl From<Tocall> for String {
    fn from(value: Tocall) -> Self {
        value.0.into()
    }
}

impl From<Tocall> for Callsign {
    fn from(value: Tocall) -> Self {
        value.0
    }
}

impl From<Callsign> for Tocall {
    fn from(value: Callsign) -> Self {
        Self(value)
    }
}

/// Makes a table of its character.
///
/// # Errors
///
/// Returns [`AprsError::InvalidSymbolTable`] for any byte but `/`, `\`, a digit
/// and an uppercase letter.
impl TryFrom<u8> for SymbolTable {
    type Error = AprsError;

    fn try_from(byte: u8) -> Result<Self, Self::Error> {
        match byte {
            b'/' => Ok(Self::Primary),
            b'\\' => Ok(Self::Alternate),
            b'0'..=b'9' | b'A'..=b'Z' => Ok(Self::Overlay(SymbolOverlay(byte))),
            _ => Err(AprsError::InvalidSymbolTable(
                SymbolTableError::InvalidSelector { byte },
            )),
        }
    }
}

impl From<SymbolTable> for u8 {
    fn from(table: SymbolTable) -> Self {
        table.as_byte()
    }
}

impl TryFrom<char> for SymbolOverlay {
    type Error = AprsError;
    fn try_from(character: char) -> Result<Self, Self::Error> {
        if !character.is_ascii() {
            return Err(AprsError::InvalidSymbolTable(SymbolTableError::NonAscii {
                character,
            }));
        }
        Self::new(character as u8)
    }
}

impl From<SymbolOverlay> for char {
    fn from(overlay: SymbolOverlay) -> Self {
        Self::from(overlay.as_byte())
    }
}

impl fmt::Display for SymbolOverlay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&char::from(*self), formatter)
    }
}

impl TryFrom<[u8; 2]> for AprsSymbol {
    type Error = AprsError;
    fn try_from(bytes: [u8; 2]) -> Result<Self, Self::Error> {
        Self::new(SymbolTable::try_from(bytes[0])?, bytes[1])
    }
}

impl From<AprsSymbol> for [u8; 2] {
    fn from(symbol: AprsSymbol) -> Self {
        [symbol.table_byte(), symbol.code()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn owned_identifiers_transfer_the_original_allocation() -> TestResult {
        let input = String::from("A1234");
        let allocation = input.as_ptr();
        let identifier = MessageId::try_from(input)?;
        assert_eq!(identifier.as_ref().as_ptr(), allocation);
        let output = String::from(identifier);
        assert_eq!(output.as_ptr(), allocation);
        assert_eq!(output, "A1234");

        let input = String::from("APK005");
        let allocation = input.as_ptr();
        let tocall = Tocall::try_from(input)?;
        assert_eq!(tocall.as_ref().as_ptr(), allocation);
        let output = String::from(tocall);
        assert_eq!(output.as_ptr(), allocation);
        assert_eq!(output, "APK005");
        Ok(())
    }

    #[test]
    fn a_number_out_of_range_is_refused_with_the_reason() {
        assert_eq!(
            Speed::from_kmh(-1.0),
            Err(AprsError::InvalidSpeed(SpeedError::Negative))
        );
        assert_eq!(
            Speed::from_knots(f64::NAN),
            Err(AprsError::InvalidSpeed(SpeedError::NonFinite))
        );
        assert_eq!(
            Speed::from_mph(f64::MAX),
            Err(AprsError::InvalidSpeed(SpeedError::ConversionOverflow))
        );
        assert_eq!(
            MiceSpeed::try_from(800),
            Err(AprsError::InvalidSpeed(SpeedError::MiceOutOfRange {
                knots: 800
            }))
        );
        assert_eq!(
            Heading::try_from(f64::NAN),
            Err(AprsError::InvalidCourse(CourseError::NonFinite))
        );
        assert_eq!(
            Course::try_from(361),
            Err(AprsError::InvalidCourse(CourseError::OutOfRange))
        );
        assert_eq!(
            Fahrenheit::try_from(-100),
            Err(AprsError::InvalidTemperature(
                TemperatureError::OutOfRange { value: -100 }
            ))
        );
    }

    #[test]
    fn an_id_or_a_symbol_is_refused_with_the_reason() {
        assert_eq!(
            MessageId::new("ABCDEF"),
            Err(AprsError::InvalidMessageId(MessageIdError::Length {
                bytes: 6
            }))
        );
        assert_eq!(
            MessageId::new("AB-1"),
            Err(AprsError::InvalidMessageId(MessageIdError::InvalidByte {
                index: 2,
                byte: b'-'
            }))
        );
        for (text, reason) in [
            ("", MessageIdError::Length { bytes: 0 }),
            ("ABCDEF", MessageIdError::Length { bytes: 6 }),
            (
                "AB-1",
                MessageIdError::InvalidByte {
                    index: 2,
                    byte: b'-',
                },
            ),
        ] {
            assert_eq!(
                MessageId::try_from(text.to_owned()),
                Err(AprsError::InvalidMessageId(reason))
            );
        }
        for text in ["", "TOOLONG", "aptest", "AP_1"] {
            assert!(matches!(
                Tocall::try_from(text.to_owned()),
                Err(AprsError::InvalidTocall(_))
            ));
        }
        assert_eq!(
            SymbolOverlay::new(b'a'),
            Err(AprsError::InvalidSymbolTable(
                SymbolTableError::InvalidOverlay { byte: b'a' }
            ))
        );
        assert_eq!(
            SymbolTable::from_compressed_byte(b'5'),
            Err(AprsError::InvalidSymbolTable(
                SymbolTableError::CompressedNumericOverlay { byte: b'5' }
            ))
        );
        assert_eq!(
            AprsSymbol::from_chars('/', 'é'),
            Err(AprsError::InvalidSymbol(SymbolError::NonAscii {
                character: 'é'
            }))
        );
    }

    #[test]
    fn both_zeros_are_one_heading() -> TestResult {
        use std::collections::{BTreeSet, HashSet};

        let positive = Heading::try_from(0.0)?;
        let negative = Heading::try_from(-0.0)?;
        assert_eq!(positive, negative, "both zeros are equal");
        assert_eq!(
            positive.cmp(&negative),
            core::cmp::Ordering::Equal,
            "both zeros have the same order"
        );
        assert_eq!(
            BTreeSet::from([positive, negative]).len(),
            1,
            "an ordered set holds one zero"
        );
        assert_eq!(
            HashSet::from([positive, negative]).len(),
            1,
            "a hash set holds one zero"
        );
        assert_eq!(
            HashSet::from([Speed::from_kmh(0.0)?, Speed::from_kmh(-0.0)?]).len(),
            1,
            "a hash set holds one zero speed"
        );
        assert!(
            Heading::try_from(180.0)? > positive,
            "a larger heading comes later"
        );
        Ok(())
    }

    #[test]
    fn numeric_and_symbol_conversions_preserve_units_and_format_flags() -> TestResult {
        let speed = MiceSpeed::try_from(799)?;
        assert_eq!(u16::from(speed), 799);
        assert_eq!(format!("{speed:#08X}"), format!("{:#08X}", 799_u16));
        let course = Course::try_from(360)?;
        assert_eq!(format!("{course:#014b}"), format!("{:#014b}", 360_u16));
        let temperature = Fahrenheit::try_from(-99)?;
        assert_eq!(format!("{temperature:#08x}"), format!("{:#08x}", -99_i16));
        assert_eq!(format!("{temperature:+06}"), format!("{:+06}", -99_i16));
        let speed = Speed::from_kmh(25.5)?;
        let heading = Heading::new(359.5)?;
        assert_eq!(
            f64::from(heading).to_bits(),
            359.5_f64.to_bits(),
            "degrees of the heading"
        );
        assert_eq!(format!("{speed:+012.3e}"), format!("{:+012.3e}", 25.5_f64));
        assert_eq!(format!("{heading:>16.2E}"), format!("{:>16.2E}", 359.5_f64));
        let symbol = AprsSymbol::try_from(*b"5>")?;
        assert_eq!(<[u8; 2]>::from(symbol), *b"5>");
        assert_eq!(u8::from(SymbolTable::try_from(b'/')?), b'/');
        assert_eq!(char::from(SymbolOverlay::try_from('A')?), 'A');
        Ok(())
    }

    #[test]
    fn speed_conversions() -> TestResult {
        let s = Speed::from_knots(10.0)?;
        assert!((s.as_kmh() - 18.52).abs() < 1e-6);
        let s = Speed::from_kmh(100.0)?;
        assert!((s.as_knots() - 53.995_680_345_6).abs() < 1e-9);
        let s = Speed::from_mph(60.0)?;
        assert!((s.as_kmh() - 96.5606).abs() < 1e-3);
        assert!((s.as_mph() - 60.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn speed_rejects_negative_non_finite_and_conversion_overflow() {
        assert!(matches!(
            Speed::from_kmh(-0.1),
            Err(AprsError::InvalidSpeed(_))
        ));
        assert!(matches!(
            Speed::from_knots(f64::NAN),
            Err(AprsError::InvalidSpeed(_))
        ));
        assert!(matches!(
            Speed::from_mph(f64::MAX),
            Err(AprsError::InvalidSpeed(_))
        ));
    }

    #[test]
    fn mice_speed_validates_wire_range() -> TestResult {
        assert_eq!(MiceSpeed::new(0)?.as_knots(), 0);
        assert_eq!(MiceSpeed::new(799)?.as_knots(), 799);
        assert!(matches!(
            MiceSpeed::new(800),
            Err(AprsError::InvalidSpeed(_))
        ));
        Ok(())
    }

    #[test]
    fn heading_validates_sensor_range() -> TestResult {
        assert!((Heading::new(0.0)?.as_degrees() - 0.0).abs() < f64::EPSILON);
        assert!((Heading::new(123.45)?.as_degrees() - 123.45).abs() < f64::EPSILON);
        assert!((Heading::new(360.0)?.as_degrees() - 360.0).abs() < f64::EPSILON);
        assert!(matches!(
            Heading::new(-0.1),
            Err(AprsError::InvalidCourse(_))
        ));
        assert!(matches!(
            Heading::new(f64::INFINITY),
            Err(AprsError::InvalidCourse(_))
        ));
        Ok(())
    }

    #[test]
    fn course_valid_range() -> TestResult {
        assert_eq!(Course::new(0)?.as_degrees(), 0);
        assert_eq!(Course::new(360)?.as_degrees(), 360);
        assert_eq!(Course::new(180)?.as_degrees(), 180);
        Ok(())
    }

    #[test]
    fn course_rejects_too_large() {
        assert!(matches!(Course::new(361), Err(AprsError::InvalidCourse(_))));
    }

    #[test]
    fn message_id_valid() -> TestResult {
        assert_eq!(MessageId::new("1")?.as_str(), "1");
        assert_eq!(MessageId::new("12345")?.as_str(), "12345");
        assert_eq!(MessageId::new("ABC")?.as_str(), "ABC");
        Ok(())
    }

    #[test]
    fn message_id_from_sequence_number_covers_u16_boundaries() {
        assert_eq!(
            MessageId::from_sequence_number(NonZeroU16::MIN).as_str(),
            "1"
        );
        assert_eq!(
            MessageId::from_sequence_number(NonZeroU16::MAX).as_str(),
            "65535"
        );
    }

    #[test]
    fn message_id_rejects_empty_or_long() {
        assert!(matches!(
            MessageId::new(""),
            Err(AprsError::InvalidMessageId(_))
        ));
        assert!(matches!(
            MessageId::new("123456"),
            Err(AprsError::InvalidMessageId(_))
        ));
    }

    #[test]
    fn message_id_rejects_non_alnum() {
        assert!(matches!(
            MessageId::new("12-3"),
            Err(AprsError::InvalidMessageId(_))
        ));
        assert!(matches!(
            MessageId::new("ab c"),
            Err(AprsError::InvalidMessageId(_))
        ));
    }

    #[test]
    fn a_symbol_table_is_read_as_it_is_written() -> TestResult {
        for (byte, table) in [
            (b'/', SymbolTable::Primary),
            (b'\\', SymbolTable::Alternate),
            (b'9', SymbolTable::Overlay(SymbolOverlay::new(b'9')?)),
            (b'Z', SymbolTable::Overlay(SymbolOverlay::new(b'Z')?)),
        ] {
            assert_eq!(SymbolTable::try_from(byte), Ok(table), "{byte:#04x}");
        }
        for byte in u8::MIN..=u8::MAX {
            let read = SymbolTable::try_from(byte);
            if matches!(byte, b'/' | b'\\' | b'0'..=b'9' | b'A'..=b'Z') {
                assert_eq!(read?.as_byte(), byte, "{byte:#04x}");
            } else {
                let error = SymbolTableError::InvalidSelector { byte };
                assert_eq!(read, Err(AprsError::InvalidSymbolTable(error)));
            }
        }
        Ok(())
    }

    #[test]
    fn aprs_symbol_round_trip() -> TestResult {
        let symbol = AprsSymbol::from_chars('/', '>')?;
        assert_eq!(symbol.table(), SymbolTable::Primary);
        assert_eq!(symbol.table_byte(), b'/');
        assert_eq!(symbol.code(), b'>');
        assert_eq!(symbol.table_char(), '/');
        assert_eq!(symbol.code_char(), '>');
        Ok(())
    }

    #[test]
    fn aprs_symbol_rejects_non_printable_code() {
        assert!(matches!(
            AprsSymbol::new(SymbolTable::Primary, b' '),
            Err(AprsError::InvalidSymbol(_))
        ));
        assert!(matches!(
            AprsSymbol::new(SymbolTable::Primary, 0x7F),
            Err(AprsError::InvalidSymbol(_))
        ));
    }

    #[test]
    fn aprs_symbol_rejects_unicode_instead_of_truncating_it() {
        assert!(matches!(
            AprsSymbol::from_chars('\u{2215}', '>'),
            Err(AprsError::InvalidSymbolTable(_))
        ));
        assert!(matches!(
            AprsSymbol::from_chars('/', '\u{013E}'),
            Err(AprsError::InvalidSymbol(_))
        ));
    }

    #[test]
    fn fahrenheit_valid_range() -> TestResult {
        assert_eq!(Fahrenheit::new(-99)?.get(), -99);
        assert_eq!(Fahrenheit::new(999)?.get(), 999);
        assert_eq!(Fahrenheit::new(72)?.get(), 72);
        Ok(())
    }

    #[test]
    fn fahrenheit_rejects_out_of_range() {
        assert!(matches!(
            Fahrenheit::new(-100),
            Err(AprsError::InvalidTemperature(_))
        ));
        assert!(matches!(
            Fahrenheit::new(1000),
            Err(AprsError::InvalidTemperature(_))
        ));
    }

    #[test]
    fn tocall_validates() -> TestResult {
        assert_eq!(Tocall::new("APK005")?.as_str(), "APK005");
        let _tc = Tocall::new("APXXXX")?;
        assert!(matches!(
            Tocall::new("toolongname"),
            Err(AprsError::InvalidTocall(_))
        ));
        assert!(matches!(Tocall::new(""), Err(AprsError::InvalidTocall(_))));
        Ok(())
    }
}
