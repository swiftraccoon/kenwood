//! The information of an APRS packet.
//!
//! [`AprsData`] has a variant for each kind of report, and
//! [`AprsData::from_bytes`] reads them. The types that several reports share
//! are here too: timestamps, the [ambiguity](PositionAmbiguity) of a position
//! and the [extensions](AprsDataExtension) in a comment.

use core::fmt;

use ax25_codec::PacketText;
use checked_newtype::{checked_integer_traits, checked_string_traits, full_range_integer_traits};
use nmea_codec::{Position, Sentence};

use crate::error::{AprsError, AprsWireTextField};
use crate::frequency::FrequencyInfo;
use crate::item::{AprsItem, AprsObject};
use crate::message::{AnnouncementLetter, AprsMessage, BulletinGroup, BulletinNumber};
use crate::position::AprsPosition;
use crate::query::AprsQuery;
use crate::status::AprsStatus;
use crate::telemetry::AprsTelemetry;
use crate::text::{decode_wire_ascii, without_line_end};
use crate::units::{Course, Speed};
use crate::weather::AprsPositionlessWeatherReport;

/// How many digits of its latitude and longitude a report leaves out, to tell
/// only roughly where the station is (APRS 1.0.1 chapter 6).
///
/// The report has a space for each of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PositionAmbiguity {
    /// None: `4903.50N`, to a hundredth of a minute.
    None,
    /// One: `4903.5 N`, to a tenth of a minute.
    OneDigit,
    /// Two: `4903.  N`, to a minute.
    TwoDigits,
    /// Three: `490 .  N`, to ten minutes.
    ThreeDigits,
    /// Four: `49  .  N`, to a degree.
    FourDigits,
}

impl PositionAmbiguity {
    /// Return the number of digits that are left out, 0 to 4.
    #[must_use]
    pub const fn masked_digits(self) -> u8 {
        match self {
            Self::None => 0,
            Self::OneDigit => 1,
            Self::TwoDigits => 2,
            Self::ThreeDigits => 3,
            Self::FourDigits => 4,
        }
    }
    pub(crate) const fn mask_minute_hundredths(self, value: u16) -> u16 {
        match self {
            Self::None => value,
            Self::OneDigit => value / 10 * 10,
            Self::TwoDigits => value / 100 * 100,
            Self::ThreeDigits => value / 1000 * 1000,
            Self::FourDigits => 0,
        }
    }
}

/// What is wrong with a timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimestampError {
    /// The time of a report does not have seven characters.
    ReportLength,
    /// The time of a weather report without a position does not have eight
    /// characters.
    WeatherLength,
    /// The time of a report does not end in `z`, `/` or `h`.
    UnknownSuffix,
    /// The time of a status is not day, hour and minute in UTC.
    StatusFormat,
    /// A number has another character than a digit.
    NonDecimal,
    /// The month is not 1 to 12.
    Month,
    /// The day is not 1 to 31.
    Day,
    /// The month does not have this day. February has 29.
    DayForMonth,
    /// The hour is above 23.
    Hour,
    /// The minute is above 59.
    Minute,
    /// The second is above 59.
    Second,
}

impl fmt::Display for TimestampError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ReportLength => "report timestamp must be exactly 7 bytes",
            Self::WeatherLength => "weather timestamp must be exactly 8 bytes",
            Self::UnknownSuffix => "7-byte timestamp must end in 'z', '/', or 'h'",
            Self::StatusFormat => "status timestamp must use DDHHMMz day/hour/minute UTC format",
            Self::NonDecimal => "timestamp components must be decimal digits",
            Self::Month => "month must be 1-12",
            Self::Day => "day must be 1-31",
            Self::DayForMonth => "day is not valid for month",
            Self::Hour => "hour must be 0-23",
            Self::Minute => "minute must be 0-59",
            Self::Second => "second must be 0-59",
        })
    }
}
impl std::error::Error for TimestampError {}

/// The time in a position or object report (APRS 1.0.1 chapter 6).
///
/// | Text | Means | Made by |
/// |---|---|---|
/// | `092345z` | day 9, 23:45 UTC | [`Self::day_hour_minute_utc`] |
/// | `092345/` | day 9, 23:45 local time | [`Self::day_hour_minute_local`] |
/// | `234517h` | 23:45:17 UTC | [`Self::hour_minute_second_utc`] |
///
/// A status has an [`AprsStatusTimestamp`](crate::AprsStatusTimestamp) and a
/// weather report without a position an [`AprsWeatherTimestamp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsReportTimestamp(AprsReportTimestampValue);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AprsReportTimestampValue {
    DayHourMinuteUtc { day: u8, hour: u8, minute: u8 },
    DayHourMinuteLocal { day: u8, hour: u8, minute: u8 },
    HourMinuteSecondUtc { hour: u8, minute: u8, second: u8 },
}

/// Which form an [`AprsReportTimestamp`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AprsReportTimestampFormat {
    /// Day, hour and minute in UTC, `DDHHMMz`.
    DayHourMinuteUtc,
    /// Day, hour and minute in local time, `DDHHMM/`.
    DayHourMinuteLocal,
    /// Hour, minute and second in UTC, `HHMMSSh`.
    HourMinuteSecondUtc,
}

impl AprsReportTimestamp {
    /// Make the time `DDHHMMz` in UTC.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTimestamp`] unless `day` is 1 to 31, `hour`
    /// 0 to 23 and `minute` 0 to 59.
    pub fn day_hour_minute_utc(day: u8, hour: u8, minute: u8) -> Result<Self, AprsError> {
        validate_day_hour_minute(day, hour, minute)?;
        Ok(Self(AprsReportTimestampValue::DayHourMinuteUtc {
            day,
            hour,
            minute,
        }))
    }

    /// Make the time `DDHHMM/` in the local time of the station.
    ///
    /// # Errors
    ///
    /// As [`Self::day_hour_minute_utc`].
    pub fn day_hour_minute_local(day: u8, hour: u8, minute: u8) -> Result<Self, AprsError> {
        validate_day_hour_minute(day, hour, minute)?;
        Ok(Self(AprsReportTimestampValue::DayHourMinuteLocal {
            day,
            hour,
            minute,
        }))
    }

    /// Make the time `HHMMSSh` in UTC.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTimestamp`] unless `hour` is 0 to 23, and
    /// `minute` and `second` 0 to 59.
    pub const fn hour_minute_second_utc(
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<Self, AprsError> {
        if hour > 23 {
            return Err(AprsError::InvalidTimestamp(TimestampError::Hour));
        }
        if minute > 59 {
            return Err(AprsError::InvalidTimestamp(TimestampError::Minute));
        }
        if second > 59 {
            return Err(AprsError::InvalidTimestamp(TimestampError::Second));
        }
        Ok(Self(AprsReportTimestampValue::HourMinuteSecondUtc {
            hour,
            minute,
            second,
        }))
    }

    /// Return which form it has.
    #[must_use]
    pub const fn format(self) -> AprsReportTimestampFormat {
        match self.0 {
            AprsReportTimestampValue::DayHourMinuteUtc { .. } => {
                AprsReportTimestampFormat::DayHourMinuteUtc
            }
            AprsReportTimestampValue::DayHourMinuteLocal { .. } => {
                AprsReportTimestampFormat::DayHourMinuteLocal
            }
            AprsReportTimestampValue::HourMinuteSecondUtc { .. } => {
                AprsReportTimestampFormat::HourMinuteSecondUtc
            }
        }
    }
}

/// Writes the seven characters.
impl fmt::Display for AprsReportTimestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            AprsReportTimestampValue::DayHourMinuteUtc { day, hour, minute } => {
                write!(formatter, "{day:02}{hour:02}{minute:02}z")
            }
            AprsReportTimestampValue::DayHourMinuteLocal { day, hour, minute } => {
                write!(formatter, "{day:02}{hour:02}{minute:02}/")
            }
            AprsReportTimestampValue::HourMinuteSecondUtc {
                hour,
                minute,
                second,
            } => write!(formatter, "{hour:02}{minute:02}{second:02}h"),
        }
    }
}

/// Reads the seven characters of one of the three forms.
///
/// # Errors
///
/// Returns [`AprsError::InvalidTimestamp`] with what is wrong.
impl core::str::FromStr for AprsReportTimestamp {
    type Err = AprsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (&[first, second, third], &[form]) = text.as_bytes().as_chunks() else {
            return Err(AprsError::InvalidTimestamp(TimestampError::ReportLength));
        };
        let (first, second, third) = (two_digits(first)?, two_digits(second)?, two_digits(third)?);
        match form {
            b'z' => Self::day_hour_minute_utc(first, second, third),
            b'/' => Self::day_hour_minute_local(first, second, third),
            b'h' => Self::hour_minute_second_utc(first, second, third),
            _ => Err(AprsError::InvalidTimestamp(TimestampError::UnknownSuffix)),
        }
    }
}

/// The time in a weather report without a position: month, day, hour and minute
/// in UTC, `MMDDHHMM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsWeatherTimestamp {
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
}

impl AprsWeatherTimestamp {
    /// Make a time in UTC.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTimestamp`] unless `month` is 1 to 12 and
    /// has the `day`, `hour` is 0 to 23 and `minute` 0 to 59. There is no year,
    /// so February has 29 days.
    pub fn month_day_hour_minute_utc(
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
    ) -> Result<Self, AprsError> {
        if month == 0 || month > 12 {
            return Err(AprsError::InvalidTimestamp(TimestampError::Month));
        }
        validate_day_hour_minute(day, hour, minute)?;
        let maximum_day = match month {
            2 => 29,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        if day > maximum_day {
            return Err(AprsError::InvalidTimestamp(TimestampError::DayForMonth));
        }
        Ok(Self {
            month,
            day,
            hour,
            minute,
        })
    }
}

/// Writes the eight digits.
impl fmt::Display for AprsWeatherTimestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:02}{:02}{:02}{:02}",
            self.month, self.day, self.hour, self.minute
        )
    }
}

/// Reads the eight digits `MMDDHHMM`.
///
/// # Errors
///
/// Returns [`AprsError::InvalidTimestamp`] with what is wrong.
impl core::str::FromStr for AprsWeatherTimestamp {
    type Err = AprsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (&[month, day, hour, minute], []) = text.as_bytes().as_chunks() else {
            return Err(AprsError::InvalidTimestamp(TimestampError::WeatherLength));
        };
        Self::month_day_hour_minute_utc(
            two_digits(month)?,
            two_digits(day)?,
            two_digits(hour)?,
            two_digits(minute)?,
        )
    }
}

/// Read a number of two digits.
const fn two_digits([tens, ones]: [u8; 2]) -> Result<u8, AprsError> {
    if tens.is_ascii_digit() && ones.is_ascii_digit() {
        Ok((tens - b'0') * 10 + (ones - b'0'))
    } else {
        Err(AprsError::InvalidTimestamp(TimestampError::NonDecimal))
    }
}

const fn validate_day_hour_minute(day: u8, hour: u8, minute: u8) -> Result<(), AprsError> {
    if day == 0 || day > 31 {
        return Err(AprsError::InvalidTimestamp(TimestampError::Day));
    }
    if hour > 23 {
        return Err(AprsError::InvalidTimestamp(TimestampError::Hour));
    }
    if minute > 59 {
        return Err(AprsError::InvalidTimestamp(TimestampError::Minute));
    }
    Ok(())
}

/// The direction in which an antenna sends best, the last digit of a [`Phg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhgDirectivity {
    /// `0`: all directions.
    Omni,
    /// `1`: 45 degrees.
    NorthEast,
    /// `2`: 90 degrees.
    East,
    /// `3`: 135 degrees.
    SouthEast,
    /// `4`: 180 degrees.
    South,
    /// `5`: 225 degrees.
    SouthWest,
    /// `6`: 270 degrees.
    West,
    /// `7`: 315 degrees.
    NorthWest,
    /// `8`: 360 degrees.
    North,
    /// `9`: not defined. It counts as all directions.
    Undefined,
}

impl PhgDirectivity {
    /// Return the digit, 0 to 9.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Omni => 0,
            Self::NorthEast => 1,
            Self::East => 2,
            Self::SouthEast => 3,
            Self::South => 4,
            Self::SouthWest => 5,
            Self::West => 6,
            Self::NorthWest => 7,
            Self::North => 8,
            Self::Undefined => 9,
        }
    }

    /// Return the direction in degrees, 45 for north-east to 360 for north, or
    /// `None` for [`Self::Omni`] and [`Self::Undefined`].
    #[must_use]
    pub const fn to_degrees(self) -> Option<u16> {
        match self {
            Self::Omni | Self::Undefined => None,
            Self::NorthEast => Some(45),
            Self::East => Some(90),
            Self::SouthEast => Some(135),
            Self::South => Some(180),
            Self::SouthWest => Some(225),
            Self::West => Some(270),
            Self::NorthWest => Some(315),
            Self::North => Some(360),
        }
    }

    /// Return whether it counts as all directions: [`Self::Omni`] and
    /// [`Self::Undefined`].
    #[must_use]
    pub const fn is_omni(self) -> bool {
        matches!(self, Self::Omni | Self::Undefined)
    }
}

/// Makes a directivity of its digit.
///
/// # Errors
///
/// Returns [`AprsError::InvalidFormat`] above 9.
impl TryFrom<u8> for PhgDirectivity {
    type Error = AprsError;

    fn try_from(digit: u8) -> Result<Self, Self::Error> {
        match digit {
            0 => Ok(Self::Omni),
            1 => Ok(Self::NorthEast),
            2 => Ok(Self::East),
            3 => Ok(Self::SouthEast),
            4 => Ok(Self::South),
            5 => Ok(Self::SouthWest),
            6 => Ok(Self::West),
            7 => Ok(Self::NorthWest),
            8 => Ok(Self::North),
            9 => Ok(Self::Undefined),
            _ => Err(AprsError::InvalidFormat),
        }
    }
}

impl From<PhgDirectivity> for u8 {
    fn from(value: PhgDirectivity) -> Self {
        value.code()
    }
}

impl fmt::Display for PhgDirectivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Omni => "omni",
            Self::NorthEast => "NE",
            Self::East => "E",
            Self::SouthEast => "SE",
            Self::South => "S",
            Self::SouthWest => "SW",
            Self::West => "W",
            Self::NorthWest => "NW",
            Self::North => "N",
            Self::Undefined => "undef",
        };
        f.write_str(s)
    }
}

/// Power, height, gain and directivity of a station: `PHG` and four characters
/// in its comment, from which maps draw how far it reaches (APRS 1.0.1 chapter
/// 7).
///
/// | Character | Means |
/// |---|---|
/// | first, `0` to `9` | power: its square in watts |
/// | second, `0` and all behind it in ASCII | height `h`: 10 × 2^h feet above the average terrain |
/// | third, `0` to `9` | gain in decibels |
/// | fourth, `0` to `9` | [`PhgDirectivity`] |
///
/// ```
/// use aprs::Phg;
///
/// let phg = Phg::try_from(*b"5132")?;
/// assert_eq!(phg.power_watts(), 25);
/// assert_eq!(phg.height_feet(), 20.0);
/// assert_eq!(phg.gain_db(), 3);
/// assert_eq!(phg.directivity().to_degrees(), Some(90));
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phg {
    power_digit: u8,
    height_exponent: u8,
    gain_db: u8,
    directivity: PhgDirectivity,
}

impl Phg {
    /// Return the power in watts, 0 to 81.
    #[must_use]
    pub fn power_watts(self) -> u32 {
        let code = u32::from(self.power_digit);
        code * code
    }
    /// Return the exponent `h` of the height, 10 × 2^h feet.
    #[must_use]
    pub const fn height_exponent(self) -> u8 {
        self.height_exponent
    }
    /// Return the height in feet above the average terrain.
    #[must_use]
    pub fn height_feet(self) -> f64 {
        10.0 * 2.0_f64.powi(i32::from(self.height_exponent))
    }
    /// Return the height as [`Self::height_feet`] does, or `None` when it does
    /// not fit, which is the case for exponents above 28.
    #[must_use]
    pub const fn height_feet_u32(self) -> Option<u32> {
        if self.height_exponent <= 28 {
            Some(10_u32 << self.height_exponent)
        } else {
            None
        }
    }
    /// Return the gain of the antenna in decibels.
    #[must_use]
    pub const fn gain_db(self) -> u8 {
        self.gain_db
    }
    /// Return the directivity of the antenna.
    #[must_use]
    pub const fn directivity(self) -> PhgDirectivity {
        self.directivity
    }
}

/// Reads the four characters behind `PHG`.
///
/// # Errors
///
/// Returns [`AprsError::InvalidFormat`] for a character that is not in the
/// table of [`Phg`].
impl TryFrom<[u8; 4]> for Phg {
    type Error = AprsError;

    fn try_from([power, height, gain, directivity]: [u8; 4]) -> Result<Self, Self::Error> {
        if !power.is_ascii_digit()
            || !gain.is_ascii_digit()
            || !directivity.is_ascii_digit()
            || !(b'0'..=127).contains(&height)
        {
            return Err(AprsError::InvalidFormat);
        }
        Ok(Self {
            power_digit: power - b'0',
            height_exponent: height - b'0',
            gain_db: gain - b'0',
            directivity: PhgDirectivity::try_from(directivity - b'0')?,
        })
    }
}

/// Writes the four characters behind `PHG`.
impl From<Phg> for [u8; 4] {
    fn from(value: Phg) -> Self {
        [
            b'0' + value.power_digit,
            b'0' + value.height_exponent,
            b'0' + value.gain_db,
            b'0' + value.directivity.code(),
        ]
    }
}

/// A course and a speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CourseSpeed {
    course: Course,
    speed: Speed,
}

impl CourseSpeed {
    /// Put a course and a speed together.
    #[must_use]
    pub const fn new(course: Course, speed: Speed) -> Self {
        Self { course, speed }
    }
    /// Return the course.
    #[must_use]
    pub const fn course(self) -> Course {
        self.course
    }
    /// Return the speed.
    #[must_use]
    pub const fn speed(self) -> Speed {
        self.speed
    }
}

/// The first character of a [`DaoExtension`], which names the map datum of the
/// position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DaoDatum(u8);

impl DaoDatum {
    /// Make a datum of a character from `!` to `{`.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] for any other byte.
    pub const fn new(byte: u8) -> Result<Self, AprsError> {
        if byte >= b'!' && byte <= b'{' {
            Ok(Self(byte))
        } else {
            Err(AprsError::InvalidFormat)
        }
    }
    /// Return the character.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(DaoDatum, u8, as_byte, AprsError);

/// What the two digits of a [`DaoExtension`] mean. The [datum](DaoDatum)
/// decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaoPrecision {
    /// There are spaces instead of digits: the extension names the datum alone.
    None,
    /// The datum is an uppercase letter: decimal digits for thousandths of a
    /// minute.
    Decimal,
    /// The datum is a lowercase letter: base-91 digits for parts of a hundredth
    /// of a minute.
    Base91,
    /// The datum is no letter: digits whose scale is not defined.
    Unspecified,
}

/// `!DAO!` in a comment: the map datum of the position and one more digit for
/// its latitude and longitude ([proposal](https://www.aprs.org/datum.txt)).
///
/// [`AprsPosition::position`] has the digits already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaoExtension {
    datum: DaoDatum,
    latitude: u8,
    longitude: u8,
    precision: DaoPrecision,
}

impl DaoExtension {
    /// Return the datum.
    #[must_use]
    pub const fn datum(self) -> DaoDatum {
        self.datum
    }
    /// Return what the digits mean.
    #[must_use]
    pub const fn precision(self) -> DaoPrecision {
        self.precision
    }
    /// Return `position` with the digits of this extension behind the hundredths
    /// of a minute of its latitude and longitude.
    ///
    /// It is `position` itself for [`DaoPrecision::None`] and
    /// [`DaoPrecision::Unspecified`].
    #[must_use]
    pub fn refine(self, position: Position) -> Position {
        // The part of a hundredth of a minute that a digit stands for.
        let part = |digit: u8| match self.precision {
            DaoPrecision::Decimal => f64::from(digit - b'0') / 10.0,
            DaoPrecision::Base91 => f64::from(digit - b'!') / 91.0,
            DaoPrecision::None | DaoPrecision::Unspecified => 0.0,
        };
        // A coordinate and its digits have the same sign.
        let extend = |degrees: f64, digit| degrees + (part(digit) / 6_000.0).copysign(degrees);
        Position::new(
            extend(position.latitude.degrees(), self.latitude),
            extend(position.longitude.degrees(), self.longitude),
        )
        .unwrap_or(position)
    }
}

/// Reads the five characters, with both exclamation marks.
///
/// # Errors
///
/// Returns [`AprsError::InvalidFormat`] without the exclamation marks, for a
/// character that is no datum, and for digits that do not fit the datum.
impl TryFrom<[u8; 5]> for DaoExtension {
    type Error = AprsError;

    fn try_from([start, datum, latitude, longitude, end]: [u8; 5]) -> Result<Self, Self::Error> {
        if start != b'!' || end != b'!' {
            return Err(AprsError::InvalidFormat);
        }
        let datum = DaoDatum::new(datum)?;
        let precision = if latitude == b' ' && longitude == b' ' {
            DaoPrecision::None
        } else if datum.0.is_ascii_uppercase()
            && latitude.is_ascii_digit()
            && longitude.is_ascii_digit()
        {
            DaoPrecision::Decimal
        } else if (b'!'..=b'{').contains(&latitude) && (b'!'..=b'{').contains(&longitude) {
            if datum.0.is_ascii_lowercase() {
                DaoPrecision::Base91
            } else if !datum.0.is_ascii_alphabetic() {
                DaoPrecision::Unspecified
            } else {
                return Err(AprsError::InvalidFormat);
            }
        } else {
            return Err(AprsError::InvalidFormat);
        };
        Ok(Self {
            datum,
            latitude,
            longitude,
            precision,
        })
    }
}

/// Writes the five characters, with both exclamation marks.
impl From<DaoExtension> for [u8; 5] {
    fn from(value: DaoExtension) -> Self {
        [b'!', value.datum.0, value.latitude, value.longitude, b'!']
    }
}

/// The values that a position report has in its comment (APRS 1.2, chapters 6
/// and 7).
///
/// ```
/// use aprs::AprsPosition;
///
/// let report = AprsPosition::from_bytes(b"!4903.50N/07201.75W>088/036/A=001234 on the road")?;
/// let values = report.extensions();
/// assert_eq!(values.altitude_feet(), Some(1_234));
/// assert_eq!(values.course_speed().map(|motion| motion.course().as_degrees()), Some(88));
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AprsDataExtension {
    course_speed: Option<CourseSpeed>,
    phg: Option<Phg>,
    altitude_ft: Option<i32>,
    dao: Option<DaoExtension>,
}

impl AprsDataExtension {
    /// Return the course and speed, `088/036` in degrees and knots at the start
    /// of the comment.
    #[must_use]
    pub const fn course_speed(&self) -> Option<CourseSpeed> {
        self.course_speed
    }
    /// Return the power, height, gain and directivity, `PHG5132` anywhere in the
    /// comment.
    #[must_use]
    pub const fn phg(&self) -> Option<Phg> {
        self.phg
    }
    /// Return the altitude in feet, `/A=001234` anywhere in the comment, or that
    /// of a compressed position.
    #[must_use]
    pub const fn altitude_feet(&self) -> Option<i32> {
        self.altitude_ft
    }
    /// Return the datum and digits, `!DAO!` anywhere in the comment.
    #[must_use]
    pub const fn dao(&self) -> Option<DaoExtension> {
        self.dao
    }
    pub(crate) const fn with_altitude(mut self, altitude: i32) -> Self {
        self.altitude_ft = Some(altitude);
        self
    }
    pub(crate) const fn without_course_speed(mut self) -> Self {
        self.course_speed = None;
        self
    }

    /// Read the values in `comment`, the text behind the position and symbol.
    pub(crate) fn from_comment(comment: &str) -> Self {
        let course_speed = parse_cse_spd(comment);
        let phg = parse_phg(comment);
        let altitude_ft = parse_altitude(comment);
        let dao = parse_dao(comment);

        Self {
            course_speed,
            phg,
            altitude_ft,
            dao,
        }
    }
}

/// Read `DDD/SSS` at the start of the comment: a course of 0 to 360 degrees and
/// a speed in knots.
fn parse_cse_spd(comment: &str) -> Option<CourseSpeed> {
    let bytes = comment.as_bytes();
    let header = bytes.get(..7)?;
    if header.get(3) != Some(&b'/') {
        return None;
    }
    let dir_bytes = header.get(..3)?;
    let spd_bytes = header.get(4..7)?;
    if !dir_bytes.iter().all(u8::is_ascii_digit) || !spd_bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let course: u16 = comment.get(0..3)?.parse().ok()?;
    let speed: u16 = comment.get(4..7)?.parse().ok()?;
    if course > 360 {
        return None;
    }
    Some(CourseSpeed::new(
        Course::new(course).ok()?,
        Speed::from_knots(f64::from(speed)).ok()?,
    ))
}

/// Read the four characters behind the first `PHG` in the comment.
fn parse_phg(comment: &str) -> Option<Phg> {
    let (_, rest) = comment.split_once("PHG")?;
    let characters: &[u8; 4] = rest.as_bytes().first_chunk()?;
    Phg::try_from(*characters).ok()
}

/// Read the six characters behind the first `/A=` in the comment: feet, with a
/// minus sign in front of them for a negative altitude.
fn parse_altitude(comment: &str) -> Option<i32> {
    let idx = comment.find("/A=")?;
    let rest = comment.get(idx + 3..)?;
    let val_str = rest.get(..6)?;
    val_str.parse::<i32>().ok()
}

/// Read the first `!DAO!` in the comment that is valid.
fn parse_dao(comment: &str) -> Option<DaoExtension> {
    comment.as_bytes().windows(5).find_map(|window| {
        let characters: [u8; 5] = window.try_into().ok()?;
        DaoExtension::try_from(characters).ok()
    })
}

/// Whether a message is for a station or a bulletin for all, which its
/// addressee decides (APRS 1.0.1 chapter 14).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MessageKind {
    /// A message to one station.
    Direct,
    /// A bulletin, `BLN0` to `BLN9`.
    Bulletin {
        /// The number of the bulletin.
        number: BulletinNumber,
    },
    /// A bulletin for a group, for example `BLN4WX` for the group `WX`.
    GroupBulletin {
        /// The number of the bulletin.
        number: BulletinNumber,
        /// The name of the group.
        group: BulletinGroup,
    },
    /// An announcement, `BLNA` to `BLNZ`. It is less urgent than a bulletin and
    /// sent less often.
    Announcement {
        /// The letter of the announcement.
        letter: AnnouncementLetter,
    },
    /// A bulletin of a weather service: the addressee begins with `NWS-`,
    /// `SKY-`, `CWA-` or `BOM-`.
    NwsBulletin,
    /// The acknowledgement or rejection of a message
    /// ([`AprsMessage::control`]).
    AckRej,
}

/// A Maidenhead locator with four or six characters, for example `EM13` or
/// `EM13qc`.
///
/// A [`Position`] gives its own:
///
/// ```
/// use aprs::MaidenheadGrid;
/// use nmea_codec::Position;
///
/// let grid = MaidenheadGrid::from(Position::new(41.714_63, -72.727_13)?);
/// assert_eq!(grid.as_str(), "FN31PR");
/// # Ok::<(), nmea_codec::CoordinateError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[doc(alias("grid square", "QTH locator"))]
pub struct MaidenheadGrid(String);

impl MaidenheadGrid {
    /// Read a locator: two letters `A` to `R`, two digits, and if there are six
    /// characters two letters `A` to `X`. The case does not matter and is kept.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] for any other text.
    pub fn new(value: &str) -> Result<Self, AprsError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsError> {
        let (field, rest) = value
            .as_bytes()
            .split_at_checked(2)
            .ok_or(AprsError::InvalidFormat)?;
        let (square, subsquare) = rest.split_at_checked(2).ok_or(AprsError::InvalidFormat)?;
        let has_letters = |pair: &[u8], last: u8| {
            pair.iter()
                .all(|letter| (b'A'..=last).contains(&letter.to_ascii_uppercase()))
        };
        if matches!(subsquare.len(), 0 | 2)
            && has_letters(field, b'R')
            && square.iter().all(u8::is_ascii_digit)
            && has_letters(subsquare, b'X')
        {
            Ok(())
        } else {
            Err(AprsError::InvalidFormat)
        }
    }
    /// Return the locator as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(MaidenheadGrid, AprsError);

/// The six characters of [`Position::grid_locator`]. Their letters are capital,
/// as APRS 1.0.1 chapter 16 wants them to be sent.
impl From<Position> for MaidenheadGrid {
    fn from(position: Position) -> Self {
        Self(position.grid_locator().to_string())
    }
}

/// The first character of [raw weather data](AprsData::RawWeather).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RawWeatherFormat {
    /// `#`.
    Hash,
    /// `*`.
    Asterisk,
}

impl RawWeatherFormat {
    /// Return the character.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Hash => b'#',
            Self::Asterisk => b'*',
        }
    }
}
impl TryFrom<u8> for RawWeatherFormat {
    type Error = AprsError;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            b'#' => Ok(Self::Hash),
            b'*' => Ok(Self::Asterisk),
            _ => Err(AprsError::InvalidFormat),
        }
    }
}
impl From<RawWeatherFormat> for u8 {
    fn from(value: RawWeatherFormat) -> Self {
        value.as_byte()
    }
}

/// The byte that says who defined [user-defined data](AprsData::UserDefined).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExperimentId(u8);
impl ExperimentId {
    /// Make an identifier. Every byte is one.
    #[must_use]
    pub const fn new(byte: u8) -> Self {
        Self(byte)
    }
    /// Return the byte.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

full_range_integer_traits!(ExperimentId, u8, as_byte);

/// A packet that another station has passed on, for example an `IGate` from the
/// Internet to the radio (APRS 1.0.1 chapter 17).
///
/// [`AprsData::from_bytes_with_destination`] reads its information. The names
/// are text, because a name on APRS-IS, such as `N0CALL-WX`, need not be an
/// AX.25 address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThirdPartyPacket {
    /// The name of the station that sent the packet.
    pub source: String,
    /// The name that the packet was sent to.
    pub destination: String,
    /// The names behind the destination, each with its asterisk if it has one.
    /// The last two are normally the network, `TCPIP` for APRS-IS, and the
    /// station that passed the packet on.
    pub path: Vec<String>,
    /// The information of the packet.
    pub information: Vec<u8>,
}

/// What a packet of the data type `$` holds.
///
/// Both forms begin with the `$`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawGps {
    /// A sentence of a GPS receiver.
    Sentence(Sentence),
    /// Any other text: the readings of an Ultimeter 2000 weather station, or a
    /// sentence that [`Sentence::parse`] refuses.
    Text(String),
}

impl RawGps {
    /// Return the text of the packet, from its `$`.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match self {
            Self::Sentence(sentence) => sentence.as_str(),
            Self::Text(text) => text.as_str(),
        }
    }
}

/// Writes [`RawGps::as_str`].
impl fmt::Display for RawGps {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The information of a packet: what a station reports. Its first character
/// decides the variant.
///
/// ```
/// use aprs::AprsData;
///
/// let AprsData::Status(status) = AprsData::from_bytes(b">Monitoring")? else {
///     return Err("another report".into());
/// };
/// assert_eq!(status.text(), "Monitoring");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Free text
///
/// Comments, status texts and the texts of messages can have any length and are
/// UTF-8 (APRS 1.2, chapter 5). U+FFFD takes the place of bytes that are none,
/// which older stations send, and of control characters. The packet still has
/// the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AprsData {
    /// `!`, `=`, `/` or `@`, and Mic-E reports: the position of the station.
    Position(AprsPosition),
    /// `:`: a message to a station, or a bulletin.
    Message(AprsMessage),
    /// `>`: a status text.
    Status(AprsStatus),
    /// `;`: the position of an object.
    Object(AprsObject),
    /// `)`: the position of an item.
    Item(AprsItem),
    /// `_`: weather without a position. Weather with a position is
    /// [`Self::Position`] ([`AprsPosition::weather`]).
    PositionlessWeather(AprsPositionlessWeatherReport),
    /// `T`: telemetry.
    Telemetry(AprsTelemetry),
    /// `?`: a query to all stations. One to a single station is a
    /// [`Self::Message`] ([`AprsMessage::query`]).
    Query(AprsQuery),
    /// `}`: a packet of another station that the sender passes on.
    ThirdParty(ThirdPartyPacket),
    /// `[`: a Maidenhead locator.
    Grid(MaidenheadGrid),
    /// `$`: a sentence of a GPS receiver, or other text that begins so.
    RawGps(RawGps),
    /// `<`: what the station can do, as names and values (APRS 1.0.1 chapter
    /// 15). `<IGATE,MSG_CNT=43` gives `IGATE` with an empty value and `MSG_CNT`
    /// with `43`.
    StationCapabilities(Vec<(String, String)>),
    /// `%`: the bytes behind it, data of an Agrelo `DFjr` direction finder.
    AgreloDfJr(Vec<u8>),
    /// `{`: data in a format that a user defined (APRS 1.0.1 chapter 18).
    UserDefined {
        /// The byte behind the `{`, which says who defined the format.
        experiment: ExperimentId,
        /// The bytes behind that.
        data: Vec<u8>,
    },
    /// `,`: the bytes behind it, invalid or test data that a receiver ignores.
    InvalidOrTest(Vec<u8>),
    /// `#` or `*`: data of a Peet Bros U-II weather station (APRS 1.0.1 chapter
    /// 12). APRS 1.1 recommends not to send it by radio.
    RawWeather {
        /// The first character.
        data_type: RawWeatherFormat,
        /// The bytes behind it.
        payload: Vec<u8>,
    },
}

impl AprsData {
    /// Read the information of a packet.
    ///
    /// Use [`Self::from_bytes_with_destination`] for received packets, because
    /// they can be Mic-E reports.
    ///
    /// Many modems add a carriage return or line feed to a packet. It is no part
    /// of a report, so only the variants with a `Vec<u8>` keep it.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::MicERequiresDestination`] for a Mic-E report,
    /// [`AprsError::InvalidFormat`] for no bytes and for a first character that
    /// APRS does not define, and otherwise the error of the type in the variant.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        let (&data_type, body) = info.split_first().ok_or(AprsError::InvalidFormat)?;
        match data_type {
            b'!' | b'=' | b'/' | b'@' => AprsPosition::from_bytes(info).map(Self::Position),
            b':' => AprsMessage::from_bytes(info).map(Self::Message),
            b'>' => AprsStatus::from_bytes(info).map(Self::Status),
            b';' => AprsObject::from_bytes(info).map(Self::Object),
            b')' => AprsItem::from_bytes(info).map(Self::Item),
            b'_' => AprsPositionlessWeatherReport::from_bytes(info).map(Self::PositionlessWeather),
            b'T' => AprsTelemetry::from_bytes(info).map(Self::Telemetry),
            b'?' => AprsQuery::from_bytes(info).map(Self::Query),
            b'}' => parse_third_party(body).map(Self::ThirdParty),
            b'[' => parse_grid(without_line_end(body)).map(Self::Grid),
            b'$' => parse_raw_gps(without_line_end(info)).map(Self::RawGps),
            b'<' => parse_capabilities(without_line_end(body)).map(Self::StationCapabilities),
            b'%' => Ok(Self::AgreloDfJr(body.to_vec())),
            b'{' => {
                let (&experiment, data) = body.split_first().ok_or(AprsError::InvalidFormat)?;
                Ok(Self::UserDefined {
                    experiment: ExperimentId::new(experiment),
                    data: data.to_vec(),
                })
            }
            b',' => Ok(Self::InvalidOrTest(body.to_vec())),
            b'#' | b'*' => Ok(Self::RawWeather {
                data_type: RawWeatherFormat::try_from(data_type)?,
                payload: body.to_vec(),
            }),
            b'`' | b'\'' | 0x1C | 0x1D => Err(AprsError::MicERequiresDestination),
            _ => Err(AprsError::InvalidFormat),
        }
    }

    /// Read the information of a packet that was sent to `destination`.
    ///
    /// A Mic-E report has its latitude in the callsign of the destination, not
    /// that of a station.
    ///
    /// ```
    /// use aprs::AprsData;
    /// use ax25_codec::Ax25Packet;
    ///
    /// let packet = Ax25Packet::from_text(b"N0CALL-7>APRS:!4903.50N/07201.75W>Mobile")?;
    /// let destination = packet.header.destination.callsign.as_str();
    /// let data = AprsData::from_bytes_with_destination(packet.information(), destination)?;
    /// assert!(matches!(data, AprsData::Position(_)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the errors of [`AprsPosition::from_mice_bytes`] for a Mic-E
    /// report, and those of [`Self::from_bytes`] for all others.
    pub fn from_bytes_with_destination(info: &[u8], destination: &str) -> Result<Self, AprsError> {
        match info.first() {
            Some(b'`' | b'\'' | 0x1C | 0x1D) => {
                AprsPosition::from_mice_bytes(destination, info).map(Self::Position)
            }
            _ => Self::from_bytes(info),
        }
    }

    /// Return the position in the packet: that of the station itself, or of the
    /// object or item that it reports.
    #[must_use]
    pub const fn position_report(&self) -> Option<&AprsPosition> {
        match self {
            Self::Position(report) => Some(report),
            Self::Object(object) => Some(&object.report),
            Self::Item(item) => Some(&item.report),
            _ => None,
        }
    }

    /// Return the frequency that the packet announces: in a status, in the
    /// comment of a position, or in the name or comment of an object or item.
    #[must_use]
    pub fn frequency(&self) -> Option<FrequencyInfo> {
        match self {
            Self::Position(report) => report.frequency(),
            Self::Status(status) => status.frequency(),
            Self::Object(object) => object.frequency(),
            Self::Item(item) => item.frequency(),
            _ => None,
        }
    }
}

fn parse_third_party(body: &[u8]) -> Result<ThirdPartyPacket, AprsError> {
    let text = PacketText::parse(body)?;
    Ok(ThirdPartyPacket {
        source: text.source().to_owned(),
        destination: text.destination().to_owned(),
        path: text.path().map(str::to_owned).collect(),
        information: text.information().to_vec(),
    })
}

fn parse_grid(body: &[u8]) -> Result<MaidenheadGrid, AprsError> {
    let text = decode_wire_ascii(AprsWireTextField::MaidenheadGrid, body)?;
    MaidenheadGrid::new(text.trim_end_matches(' '))
}

fn parse_raw_gps(info: &[u8]) -> Result<RawGps, AprsError> {
    let text = decode_wire_ascii(AprsWireTextField::RawGps, info)?;
    Ok(Sentence::parse(text).map_or_else(|_| RawGps::Text(text.to_owned()), RawGps::Sentence))
}

/// Read names, some with a value behind `=`, that commas separate.
fn parse_capabilities(body: &[u8]) -> Result<Vec<(String, String)>, AprsError> {
    let text = decode_wire_ascii(AprsWireTextField::StationCapabilities, body)?;
    Ok(text
        .split(',')
        .map(str::trim)
        .filter(|capability| !capability.is_empty())
        .map(|capability| capability.split_once('=').unwrap_or((capability, "")))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect())
}

#[cfg(test)]
mod tests {
    use ax25_codec::PacketTextError;
    use nmea_codec::RawSentence;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_first_byte_selects_the_kind_of_a_report() -> TestResult {
        let read = AprsData::from_bytes;
        assert!(
            matches!(read(b"!4903.50N/07201.75W-Test")?, AprsData::Position(_)),
            "position"
        );
        assert!(
            matches!(read(b":N0CALL   :Hello{1")?, AprsData::Message(_)),
            "message"
        );
        assert!(
            matches!(read(b">Status text")?, AprsData::Status(_)),
            "status"
        );
        assert!(
            matches!(
                read(b";OBJNAME  *092345z4903.50N/07201.75W-")?,
                AprsData::Object(_)
            ),
            "object"
        );
        assert!(
            matches!(read(b")ITEM!4903.50N/07201.75W-")?, AprsData::Item(_)),
            "item"
        );
        assert!(
            matches!(
                read(b"_01011234c180s005g...t072")?,
                AprsData::PositionlessWeather(_)
            ),
            "weather without a position"
        );
        for refused in [b"".as_slice(), b"~text", b"{"] {
            assert_eq!(
                read(refused),
                Err(AprsError::InvalidFormat),
                "{}",
                refused.escape_ascii()
            );
        }
        Ok(())
    }

    #[test]
    fn a_mice_report_needs_the_destination() -> TestResult {
        for data_type in [b'`', b'\'', 0x1C, 0x1D] {
            let info = [data_type, 125, 73, 58, 40, 40, 40, b'>', b'/'];
            assert_eq!(
                AprsData::from_bytes(&info),
                Err(AprsError::MicERequiresDestination),
                "data type {data_type:#04x} alone"
            );
            assert_eq!(
                AprsData::from_bytes_with_destination(&info, "SUQU5P")?,
                AprsData::Position(AprsPosition::from_mice_bytes("SUQU5P", &info)?),
                "data type {data_type:#04x} with its destination"
            );
        }
        for info in [b"!4903.50N/07201.75W-Test".as_slice(), b""] {
            assert_eq!(
                AprsData::from_bytes_with_destination(info, "APRS"),
                AprsData::from_bytes(info),
                "every other report is read without the destination"
            );
        }
        Ok(())
    }

    #[test]
    fn a_report_that_is_not_read_further_keeps_its_bytes() -> TestResult {
        for (info, expected) in [
            (
                b"%\x01\x02\x03\xFF\r".as_slice(),
                AprsData::AgreloDfJr(vec![1, 2, 3, 0xFF, b'\r']),
            ),
            (
                b"{Adata payload\n",
                AprsData::UserDefined {
                    experiment: ExperimentId::new(b'A'),
                    data: b"data payload\n".to_vec(),
                },
            ),
            (
                b",test frame\r\n",
                AprsData::InvalidOrTest(b"test frame\r\n".to_vec()),
            ),
            (
                b"#0123*4567",
                AprsData::RawWeather {
                    data_type: RawWeatherFormat::Hash,
                    payload: b"0123*4567".to_vec(),
                },
            ),
            (
                b"*0123 4567",
                AprsData::RawWeather {
                    data_type: RawWeatherFormat::Asterisk,
                    payload: b"0123 4567".to_vec(),
                },
            ),
        ] {
            assert_eq!(
                AprsData::from_bytes(info)?,
                expected,
                "{}",
                info.escape_ascii()
            );
        }
        Ok(())
    }

    #[test]
    fn a_third_party_packet_is_divided_into_its_parts() -> TestResult {
        let packet = AprsData::from_bytes(b"}N0CALL-WX>APRS,TCPIP,W1AW*:>Colons: \xFF\r")?;
        assert_eq!(
            packet,
            AprsData::ThirdParty(ThirdPartyPacket {
                source: "N0CALL-WX".to_owned(),
                destination: "APRS".to_owned(),
                path: vec!["TCPIP".to_owned(), "W1AW*".to_owned()],
                information: b">Colons: \xFF\r".to_vec(),
            }),
            "the information keeps its colons and its bytes"
        );
        for (info, separator) in [
            (b"}W1AW>APRS,TCPIP*".as_slice(), ':'),
            (b"}W1AW,TCPIP*:>text", '>'),
            (b"}", ':'),
        ] {
            assert_eq!(
                AprsData::from_bytes(info),
                Err(PacketTextError::MissingSeparator(separator).into()),
                "{}",
                info.escape_ascii()
            );
        }
        let not_text = AprsData::from_bytes(b"}\xFF>APRS:>text");
        assert!(
            matches!(
                not_text,
                Err(AprsError::InvalidThirdPartyPacket(
                    PacketTextError::NotText(_)
                ))
            ),
            "{not_text:?}"
        );
        Ok(())
    }

    #[test]
    fn a_grid_locator_has_two_or_three_pairs_in_their_ranges() -> TestResult {
        for locator in [
            "AA00", "IO91", "RR99", "aa00", "IO91SX", "AA00aa", "RR99xx", "AA00XX", "Aa00bX",
        ] {
            assert_eq!(
                MaidenheadGrid::new(locator)?.as_str(),
                locator,
                "the letters keep their case"
            );
            assert_eq!(
                AprsData::from_bytes(format!("[{locator} \r").as_bytes())?,
                AprsData::Grid(MaidenheadGrid::new(locator)?),
                "{locator}"
            );
        }
        for refused in [
            "", "AB", "ABC", "AA0", "AA00!", "AA00a", "AA00aaa", "SA00", "AS00", "AAaa", "AA0a",
            "AA00!!", "AA00ya", "AA00ay", "AA00YA", "éA00",
        ] {
            assert_eq!(
                MaidenheadGrid::new(refused),
                Err(AprsError::InvalidFormat),
                "{refused}"
            );
        }
        assert_eq!(
            AprsData::from_bytes(b"[EM13\xFFc"),
            Err(AprsError::InvalidTextByte {
                field: AprsWireTextField::MaidenheadGrid,
                index: 4,
                byte: 0xFF,
            }),
            "the error names the byte"
        );

        let owned = String::from("Aa00bX");
        let allocation = owned.as_ptr();
        let grid = MaidenheadGrid::try_from(owned)?;
        assert_eq!(grid.as_str().as_ptr(), allocation, "the text is not copied");
        assert!(
            MaidenheadGrid::try_from(String::from("ZZ00")).is_err(),
            "Z is behind the last field"
        );
        Ok(())
    }

    #[test]
    fn the_grid_locator_of_a_position_can_be_sent() -> TestResult {
        for (latitude, longitude, locator) in [
            (0.0, 0.0, "JJ00AA"),
            (-90.0, -180.0, "AA00AA"),
            (90.0, 180.0, "AR09AX"),
            (90.0, 179.999_999, "RR99XX"),
        ] {
            let grid = MaidenheadGrid::from(Position::new(latitude, longitude)?);
            assert_eq!(grid.as_str(), locator, "{latitude}, {longitude}");
            assert_eq!(
                AprsData::from_bytes(format!("[{grid}").as_bytes())?,
                AprsData::Grid(grid)
            );
        }
        Ok(())
    }

    #[test]
    fn a_raw_gps_packet_holds_a_sentence_or_text() -> TestResult {
        let sentence = RawSentence::new("GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,,,")?;
        let read = AprsData::from_bytes(format!("{sentence}\r\n").as_bytes())?;
        let AprsData::RawGps(RawGps::Sentence(Sentence::Rmc(rmc))) = &read else {
            return Err(format!("expected an RMC sentence, got {read:?}").into());
        };
        assert_eq!(rmc.raw(), &sentence, "the sentence as it was sent");
        assert_eq!(rmc.speed_knots(), Some(22.4), "the fields of the sentence");

        for text in [
            "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,,,",
            "$GPGLL,4807.038,N,01131.000,E,123519,A*00",
            "$ULTW0031003702CE0069----000086A00001----011901CC00000005",
        ] {
            assert_eq!(
                AprsData::from_bytes(text.as_bytes())?,
                AprsData::RawGps(RawGps::Text(text.to_owned())),
                "{text}"
            );
        }
        assert_eq!(
            AprsData::from_bytes(b"$GP\xFF"),
            Err(AprsError::InvalidTextByte {
                field: AprsWireTextField::RawGps,
                index: 3,
                byte: 0xFF,
            }),
            "the error names the byte"
        );
        Ok(())
    }

    #[test]
    fn capabilities_are_names_with_or_without_a_value() -> TestResult {
        let read = AprsData::from_bytes(b"<IGATE,MSG_CNT=10,, LOC_CNT = 42\r\n")?;
        let expected = [("IGATE", ""), ("MSG_CNT", "10"), ("LOC_CNT", "42")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(
            read,
            AprsData::StationCapabilities(expected.to_vec()),
            "empty entries and spaces are left out"
        );
        Ok(())
    }

    #[test]
    fn parse_extensions_cse_spd() -> TestResult {
        let ext = AprsDataExtension::from_comment("088/036");
        let motion = ext.course_speed().ok_or("course/speed")?;
        assert_eq!(motion.course().as_degrees(), 88);
        assert!((motion.speed().as_knots() - 36.0).abs() < f64::EPSILON);
        assert!(ext.phg.is_none());
        assert!(ext.altitude_ft.is_none());
        assert!(ext.dao.is_none());
        Ok(())
    }

    #[test]
    fn parse_extensions_cse_spd_with_comment() -> TestResult {
        let ext = AprsDataExtension::from_comment("270/015via Mic-E");
        let motion = ext.course_speed().ok_or("course/speed")?;
        assert_eq!(motion.course().as_degrees(), 270);
        assert!((motion.speed().as_knots() - 15.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn parse_extensions_cse_spd_invalid_course() {
        let ext = AprsDataExtension::from_comment("999/050");
        assert!(ext.course_speed.is_none());
    }

    #[test]
    fn parse_extensions_cse_spd_not_at_start() {
        let ext = AprsDataExtension::from_comment("xx088/036");
        assert!(ext.course_speed.is_none());
    }

    #[test]
    fn parse_extensions_phg() -> TestResult {
        let ext = AprsDataExtension::from_comment("PHG5132");
        let phg = ext.phg.ok_or("phg missing")?;
        assert_eq!(phg.power_watts(), 25);
        assert!((phg.height_feet() - 20.0).abs() < f64::EPSILON);
        assert_eq!(phg.gain_db(), 3);
        assert_eq!(phg.directivity(), PhgDirectivity::East);
        assert_eq!(phg.directivity().to_degrees(), Some(90));
        Ok(())
    }

    #[test]
    fn parse_extensions_phg_omni() -> TestResult {
        let ext = AprsDataExtension::from_comment("PHG2360");
        let phg = ext.phg.ok_or("phg missing")?;
        assert_eq!(phg.power_watts(), 4);
        assert!((phg.height_feet() - 80.0).abs() < f64::EPSILON);
        assert_eq!(phg.gain_db(), 6);
        assert_eq!(phg.directivity(), PhgDirectivity::Omni);
        assert_eq!(phg.directivity().to_degrees(), None);
        assert!(phg.directivity().is_omni());
        Ok(())
    }

    #[test]
    fn parse_extensions_phg_in_comment() -> TestResult {
        let ext = AprsDataExtension::from_comment("some text PHG5132 more text");
        let phg = ext.phg.ok_or("phg missing")?;
        assert_eq!(phg.power_watts(), 25);
        Ok(())
    }

    #[test]
    fn phg_directivity_undefined_is_omni() {
        let d = PhgDirectivity::Undefined;
        assert_eq!(d.to_degrees(), None);
        assert!(d.is_omni());
    }

    #[test]
    fn phg_directivity_all_codes_round_trip() -> TestResult {
        let expectations: [(u8, PhgDirectivity, Option<u16>, &str); 10] = [
            (0, PhgDirectivity::Omni, None, "omni"),
            (1, PhgDirectivity::NorthEast, Some(45), "NE"),
            (2, PhgDirectivity::East, Some(90), "E"),
            (3, PhgDirectivity::SouthEast, Some(135), "SE"),
            (4, PhgDirectivity::South, Some(180), "S"),
            (5, PhgDirectivity::SouthWest, Some(225), "SW"),
            (6, PhgDirectivity::West, Some(270), "W"),
            (7, PhgDirectivity::NorthWest, Some(315), "NW"),
            (8, PhgDirectivity::North, Some(360), "N"),
            (9, PhgDirectivity::Undefined, None, "undef"),
        ];
        for (code, expected, degrees, label) in expectations {
            let parsed = PhgDirectivity::try_from(code)?;
            assert_eq!(parsed, expected, "code {code} parsed to wrong variant");
            assert_eq!(parsed.to_degrees(), degrees, "code {code} wrong degrees");
            assert_eq!(format!("{parsed}"), label, "code {code} wrong display");
        }
        Ok(())
    }

    #[test]
    fn phg_directivity_rejects_out_of_range() {
        for code in 10..=u8::MAX {
            assert_eq!(
                PhgDirectivity::try_from(code),
                Err(AprsError::InvalidFormat),
                "code {code}"
            );
        }
    }

    #[test]
    fn phg_height_extends_beyond_9() -> TestResult {
        // The characters behind `9` are for balloons and satellites (APRS 1.0.1
        // p.28).
        let ext = AprsDataExtension::from_comment("PHG5:30");
        let phg = ext.phg.ok_or("phg missing")?;
        assert!(
            (phg.height_feet() - 10_240.0).abs() < f64::EPSILON,
            "':' should decode to 10240 ft"
        );
        Ok(())
    }

    #[test]
    fn phg_height_balloon_range() -> TestResult {
        let ext = AprsDataExtension::from_comment("PHG3;30");
        let phg = ext.phg.ok_or("phg missing")?;
        assert!((phg.height_feet() - 20_480.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn phg_height_rejects_below_zero_ascii() {
        let ext = AprsDataExtension::from_comment("PHG5 30");
        assert!(ext.phg.is_none(), "space height should be rejected");
    }

    #[test]
    fn a_time_is_read_as_it_is_written() -> TestResult {
        for (text, time, format) in [
            (
                "092345z",
                AprsReportTimestamp::day_hour_minute_utc(9, 23, 45)?,
                AprsReportTimestampFormat::DayHourMinuteUtc,
            ),
            (
                "110000/",
                AprsReportTimestamp::day_hour_minute_local(11, 0, 0)?,
                AprsReportTimestampFormat::DayHourMinuteLocal,
            ),
            (
                "120001h",
                AprsReportTimestamp::hour_minute_second_utc(12, 0, 1)?,
                AprsReportTimestampFormat::HourMinuteSecondUtc,
            ),
        ] {
            assert_eq!(text.parse(), Ok(time), "{text} is read");
            assert_eq!(time.to_string(), text, "{text} is written");
            assert_eq!(time.format(), format, "form of {text}");
        }
        let time = AprsWeatherTimestamp::month_day_hour_minute_utc(10, 9, 23, 45)?;
        assert_eq!("10092345".parse(), Ok(time), "a weather report is read");
        assert_eq!(time.to_string(), "10092345", "a weather report is written");
        Ok(())
    }

    #[test]
    fn a_time_in_another_form_is_refused() {
        for (text, error) in [
            ("", TimestampError::ReportLength),
            ("123456", TimestampError::ReportLength),
            ("10092345", TimestampError::ReportLength),
            ("1234567890", TimestampError::ReportLength),
            ("123456X", TimestampError::UnknownSuffix),
            ("1A2345z", TimestampError::NonDecimal),
            ("+92345z", TimestampError::NonDecimal),
            ("é2345z", TimestampError::NonDecimal),
            ("002345z", TimestampError::Day),
            ("322345/", TimestampError::Day),
            ("092445z", TimestampError::Hour),
            ("092360z", TimestampError::Minute),
            ("240000h", TimestampError::Hour),
            ("236000h", TimestampError::Minute),
            ("235960h", TimestampError::Second),
        ] {
            assert_eq!(
                text.parse::<AprsReportTimestamp>(),
                Err(AprsError::InvalidTimestamp(error)),
                "{text:?}"
            );
        }
        for (text, error) in [
            ("0101123", TimestampError::WeatherLength),
            ("010112345", TimestampError::WeatherLength),
            ("01AA1234", TimestampError::NonDecimal),
            ("13011234", TimestampError::Month),
            ("02301234", TimestampError::DayForMonth),
            ("01012400", TimestampError::Hour),
        ] {
            assert_eq!(
                text.parse::<AprsWeatherTimestamp>(),
                Err(AprsError::InvalidTimestamp(error)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn aprs_timestamp_constructors_reject_invalid_components() {
        assert!(AprsReportTimestamp::day_hour_minute_utc(0, 0, 0).is_err());
        assert!(AprsReportTimestamp::day_hour_minute_local(32, 0, 0).is_err());
        assert!(AprsReportTimestamp::hour_minute_second_utc(24, 0, 0).is_err());
        assert!(AprsReportTimestamp::hour_minute_second_utc(0, 60, 0).is_err());
        assert!(AprsReportTimestamp::hour_minute_second_utc(0, 0, 60).is_err());
    }

    #[test]
    fn aprs_weather_timestamp_rejects_invalid_components() {
        assert!(AprsWeatherTimestamp::month_day_hour_minute_utc(0, 1, 0, 0).is_err());
        assert!(AprsWeatherTimestamp::month_day_hour_minute_utc(13, 1, 0, 0).is_err());
        assert!(AprsWeatherTimestamp::month_day_hour_minute_utc(2, 30, 0, 0).is_err());
        assert!(AprsWeatherTimestamp::month_day_hour_minute_utc(4, 31, 0, 0).is_err());
    }

    #[test]
    fn phg_height_separates_protocol_and_integer_representation() -> TestResult {
        let phg = AprsDataExtension::from_comment("PHG5M30")
            .phg()
            .ok_or("PHG height")?;
        assert_eq!(phg.height_exponent(), 29);
        assert!((phg.height_feet() - 5_368_709_120.0).abs() < f64::EPSILON);
        assert_eq!(phg.height_feet_u32(), None);
        assert!(
            Phg::try_from([b'5', 127, b'3', b'0'])?
                .height_feet()
                .is_finite()
        );
        assert!(Phg::try_from([b'5', 128, b'3', b'0']).is_err());
        Ok(())
    }

    #[test]
    fn parse_extensions_altitude() {
        let ext = AprsDataExtension::from_comment("some comment /A=001234 more");
        assert_eq!(ext.altitude_ft, Some(1234));
    }

    #[test]
    fn parse_extensions_altitude_negative() {
        let ext = AprsDataExtension::from_comment("/A=-00100");
        assert_eq!(ext.altitude_ft, Some(-100));
    }

    #[test]
    fn parse_extensions_altitude_zeros() {
        let ext = AprsDataExtension::from_comment("/A=000000");
        assert_eq!(ext.altitude_ft, Some(0));
    }

    #[test]
    fn parse_extensions_dao_human_readable() -> TestResult {
        let dao = AprsDataExtension::from_comment("text !W23! more")
            .dao()
            .ok_or("dao missing")?;
        assert_eq!(<[u8; 5]>::from(dao), *b"!W23!");
        assert_eq!(dao.precision(), DaoPrecision::Decimal);
        Ok(())
    }

    #[test]
    fn parse_extensions_dao_base91() -> TestResult {
        let dao = AprsDataExtension::from_comment("!wAb!")
            .dao()
            .ok_or("dao missing")?;
        assert_eq!(<[u8; 5]>::from(dao), *b"!wAb!");
        assert_eq!(dao.precision(), DaoPrecision::Base91);
        Ok(())
    }

    #[test]
    fn a_position_report_is_about_a_station_an_object_or_an_item() -> TestResult {
        let place = Position::new(35.25, -97.75)?;
        for (info, position) in [
            (b"!3515.00N/09745.00W>".as_slice(), Some(place)),
            (b";EVENT    *092345z3515.00N/09745.00W>", Some(place)),
            (b")MARKER!3515.00N/09745.00W>", Some(place)),
            (b">at 3515.00N/09745.00W", None),
        ] {
            let data = AprsData::from_bytes(info)?;
            assert_eq!(
                data.position_report().map(AprsPosition::position),
                position,
                "{data:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_dao_extension_moves_a_position_away_from_the_equator_and_greenwich() -> TestResult {
        // 49 degrees 3.50 minutes north and 72 degrees 1.75 minutes west.
        let north_west = (49.0 + 3.50 / 60.0, -(72.0 + 1.75 / 60.0));
        for (extension, position, (latitude, longitude)) in [
            // 3.502 and 1.753 minutes.
            (
                b"!W23!",
                north_west,
                (49.0 + 3.502 / 60.0, -(72.0 + 1.753 / 60.0)),
            ),
            (
                b"!W23!",
                (-north_west.0, -north_west.1),
                (-(49.0 + 3.502 / 60.0), 72.0 + 1.753 / 60.0),
            ),
            // 32 and 65 of 91 parts of a hundredth of a minute.
            (
                b"!wAb!",
                north_west,
                (
                    49.0 + (3.50 + 0.01 * 32.0 / 91.0) / 60.0,
                    -(72.0 + (1.75 + 0.01 * 65.0 / 91.0) / 60.0),
                ),
            ),
            // Only a datum, digits of an unknown scale, and beyond the pole.
            (b"!W  !", north_west, north_west),
            (b"!123!", north_west, north_west),
            (b"!W23!", (90.0, 0.0), (90.0, 0.0)),
        ] {
            let refined =
                DaoExtension::try_from(*extension)?.refine(Position::new(position.0, position.1)?);
            let expected = Position::new(latitude, longitude)?;
            // A tenth of a millimeter.
            assert!(
                refined.distance_km(expected) < 1e-7,
                "{}: {refined} is not {expected}",
                extension.escape_ascii()
            );
        }
        Ok(())
    }

    #[test]
    fn parse_extensions_combined() -> TestResult {
        let ext = AprsDataExtension::from_comment("088/036PHG5132/A=001234");
        let motion = ext.course_speed().ok_or("course/speed")?;
        assert_eq!(motion.course().as_degrees(), 88);
        assert!((motion.speed().as_knots() - 36.0).abs() < f64::EPSILON);
        assert!(ext.phg.is_some());
        assert_eq!(ext.altitude_ft, Some(1234));
        Ok(())
    }

    #[test]
    fn parse_extensions_empty() {
        let ext = AprsDataExtension::from_comment("");
        assert!(ext.course_speed.is_none());
        assert!(ext.phg.is_none());
        assert!(ext.altitude_ft.is_none());
        assert!(ext.dao.is_none());
    }

    #[test]
    fn dao_null_unknown_datum_and_malformed_candidates_are_distinct() -> TestResult {
        let null = DaoExtension::try_from(*b"!W  !")?;
        assert_eq!(null.datum().as_byte(), b'W');
        assert_eq!(null.precision(), DaoPrecision::None);
        let unknown = DaoExtension::try_from(*b"!123!")?;
        assert_eq!(unknown.precision(), DaoPrecision::Unspecified);
        assert_eq!(<[u8; 5]>::from(unknown), *b"!123!");
        for bytes in [*b"!W2 !", *b"!WAB!", *b"!w|b!", *b"xW23!"] {
            assert!(DaoExtension::try_from(bytes).is_err(), "accepted {bytes:?}");
        }
        let later = AprsDataExtension::from_comment("!WAB! !W23!").dao();
        assert_eq!(
            later.map(<[u8; 5]>::from),
            Some(*b"!W23!"),
            "a text that is no extension is passed over"
        );
        Ok(())
    }
}
