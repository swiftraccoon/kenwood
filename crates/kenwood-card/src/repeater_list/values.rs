//! The values in the columns of the repeater and hotspot list.

use std::fmt;
use std::num::{NonZeroU16, NonZeroU32};
use std::str::FromStr;

use crate::field::sealed::Value;
use crate::field::{FieldValue, ValueError};
use crate::value::{Callsign, decimal, error, spellings, whole, write_decimal};

spellings! {
    /// Whether something is on, as in the column `Lockout`.
    pub enum Switch: "`Off` or `On`" {
        /// `Off`.
        Off = "Off",
        /// `On`.
        On = "On",
    }
}

spellings! {
    /// Where the radio transmits, seen from the frequency that it receives: the
    /// column `Shift`.
    pub enum Shift: "`Off`, `+` or `-`" {
        /// `Off`: on the same frequency.
        Off = "Off",
        /// `+`: above it, by the offset.
        Plus = "+",
        /// `-`: below it, by the offset.
        Minus = "-",
    }
}

spellings! {
    /// The kind of a repeater: the column `Mode`.
    ///
    /// Kenwood's list has `Digital` alone. A TM-D750 writes and reads all three.
    pub enum RepeaterMode: "`Digital`, `FM` or `FM-N`" {
        /// `Digital`: a D-STAR repeater.
        Digital = "Digital",
        /// `FM`: an analog repeater.
        Fm = "FM",
        /// `FM-N`: an analog repeater with narrow FM.
        FmNarrow = "FM-N",
    }
}

spellings! {
    /// How well the position of a repeater is known: the column `Position`.
    pub enum PositionAccuracy: "`Invalid`, `Approx.` or `Exact`" {
        /// `Invalid`: the row has no position, whatever the cells of its latitude
        /// and longitude say.
        Invalid = "Invalid",
        /// `Approx.`: the position is approximate.
        Approximate = "Approx.",
        /// `Exact`: the position is exact.
        Exact = "Exact",
    }
}

spellings! {
    /// The side of the equator: the column `N/S`.
    pub enum NorthSouth: "`N` or `S`" {
        /// `N`: north of it.
        North = "N",
        /// `S`: south of it.
        South = "S",
    }
}

spellings! {
    /// The side of the prime meridian: the column `E/W`.
    pub enum EastWest: "`E` or `W`" {
        /// `E`: east of it.
        East = "E",
        /// `W`: west of it.
        West = "W",
    }
}

/// The side of the earth on which an [`Angle`](super::Angle) lies:
/// [`NorthSouth`] for a latitude and [`EastWest`] for a longitude. The trait is
/// sealed.
pub trait Hemisphere: FieldValue + side::Side {}

impl<T: FieldValue + side::Side> Hemisphere for T {}

pub(super) mod side {
    /// What an angle needs to know about its side of the earth.
    pub trait Side: PartialEq + Sized {
        /// The largest angle, in degrees.
        const LIMIT: u8;
        /// The side on which decimal degrees are negative.
        const NEGATIVE: Self;
    }
}

impl side::Side for NorthSouth {
    const LIMIT: u8 = 90;
    const NEGATIVE: Self = Self::South;
}

impl side::Side for EastWest {
    const LIMIT: u8 = 180;
    const NEGATIVE: Self = Self::West;
}

/// The gateway of a repeater, for which the column `Gateway` can be empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Gateway(Option<Callsign>);

impl Gateway {
    /// No gateway: an empty cell.
    pub const NONE: Self = Self(None);

    /// The callsign of the gateway, if there is one.
    #[must_use]
    pub const fn callsign(self) -> Option<Callsign> {
        self.0
    }
}

impl From<Callsign> for Gateway {
    fn from(callsign: Callsign) -> Self {
        Self(Some(callsign))
    }
}

impl FromStr for Gateway {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Ok(Self::NONE);
        }
        text.parse()
            .map(|callsign| Self(Some(callsign)))
            .map_err(|_callsign| error::<Self>())
    }
}

impl fmt::Display for Gateway {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.map_or(Ok(()), |callsign| callsign.fmt(formatter))
    }
}

impl Value for Gateway {
    const EXPECTED: &'static str = "nothing or a callsign of 1 to 8 characters";
}

/// The number of a world region, country or group: the columns `Wn`, `Cn` and
/// `Gn`. It is 1 or more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceNumber(NonZeroU16);

impl PlaceNumber {
    /// Take `number` as the number of a place.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] for 0.
    pub fn new(number: u16) -> Result<Self, ValueError> {
        NonZeroU16::new(number).map(Self).ok_or_else(error::<Self>)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0.get()
    }
}

impl FromStr for PlaceNumber {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(whole(text).ok_or_else(error::<Self>)?)
    }
}

impl fmt::Display for PlaceNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Value for PlaceNumber {
    const EXPECTED: &'static str = "a number from 1 to 65535";
}

/// The frequency on which a repeater sends: the column `Frequency`.
///
/// The file has it in megahertz, with at most six digits after the point.
///
/// ```
/// use kenwood_card::repeater_list::Frequency;
///
/// let frequency: Frequency = "434.32".parse()?;
/// assert_eq!(frequency.hertz(), 434_320_000);
/// assert_eq!(Frequency::from_hertz(145_300_000)?.to_string(), "145.3");
/// # Ok::<(), kenwood_card::ValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Frequency(NonZeroU32);

impl Frequency {
    /// Take a frequency in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] for 0.
    pub fn from_hertz(hertz: u32) -> Result<Self, ValueError> {
        NonZeroU32::new(hertz).map(Self).ok_or_else(error::<Self>)
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn hertz(self) -> u32 {
        self.0.get()
    }
}

impl FromStr for Frequency {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hertz(decimal(text, 6).ok_or_else(error::<Self>)?)
    }
}

impl fmt::Display for Frequency {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_decimal(formatter, self.hertz(), 6)
    }
}

impl Value for Frequency {
    const EXPECTED: &'static str = "a frequency in megahertz, such as `434.32`";
}

/// How far apart a repeater receives and sends: the column `Offset`.
///
/// The file has it in megahertz, with at most six digits after the point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Offset(u32);

impl Offset {
    /// Take an offset in hertz.
    #[must_use]
    pub const fn from_hertz(hertz: u32) -> Self {
        Self(hertz)
    }

    /// The offset in hertz.
    #[must_use]
    pub const fn hertz(self) -> u32 {
        self.0
    }
}

impl FromStr for Offset {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        decimal(text, 6).map(Self).ok_or_else(error::<Self>)
    }
}

impl fmt::Display for Offset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_decimal(formatter, self.0, 6)
    }
}

impl Value for Offset {
    const EXPECTED: &'static str = "an offset in megahertz, such as `0.6`";
}

/// The whole degrees of an [`Angle`](super::Angle), from 0 to 180: the columns
/// `Lat DD` and `Lon DDD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Degrees(u8);

impl Degrees {
    /// Take a number of degrees.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] above 180.
    pub const fn new(degrees: u8) -> Result<Self, ValueError> {
        if degrees > 180 {
            return Err(error::<Self>());
        }
        Ok(Self(degrees))
    }

    /// The number of degrees.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl FromStr for Degrees {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(whole(text).ok_or_else(error::<Self>)?)
    }
}

impl fmt::Display for Degrees {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Value for Degrees {
    const EXPECTED: &'static str = "whole degrees, up to 90 or 180";
}

/// The minutes of an [`Angle`](super::Angle), below 60: the columns `Lat MM.mm`
/// and `Lon MM.mm`.
///
/// The file has them with at most four digits after the point. Kenwood's own
/// list and the files of a TM-D750 have at most two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Minutes(u32);

impl Minutes {
    /// Take a number of ten-thousandths of a minute.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] from 600,000, a whole degree.
    pub const fn from_ten_thousandths(number: u32) -> Result<Self, ValueError> {
        if number >= 600_000 {
            return Err(error::<Self>());
        }
        Ok(Self(number))
    }

    /// The minutes as a number of ten-thousandths of a minute.
    #[must_use]
    pub const fn ten_thousandths(self) -> u32 {
        self.0
    }
}

impl FromStr for Minutes {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_ten_thousandths(decimal(text, 4).ok_or_else(error::<Self>)?)
    }
}

impl fmt::Display for Minutes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_decimal(formatter, self.0, 4)
    }
}

impl Value for Minutes {
    const EXPECTED: &'static str = "minutes below 60, such as `41.97`";
}

/// By how much the local time is ahead of UTC: the column `Time Zone`.
///
/// ```
/// use kenwood_card::repeater_list::UtcOffset;
///
/// let offset: UtcOffset = "-03:30".parse()?;
/// assert_eq!(offset.minutes(), -210);
/// assert_eq!(UtcOffset::from_minutes(540)?.to_string(), "+09:00");
/// # Ok::<(), kenwood_card::ValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct UtcOffset(i16);

impl UtcOffset {
    /// Take a number of minutes, which is negative west of UTC.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] for more than 14 hours, 840 minutes, in either
    /// direction.
    pub const fn from_minutes(minutes: i16) -> Result<Self, ValueError> {
        if minutes < -840 || minutes > 840 {
            return Err(error::<Self>());
        }
        Ok(Self(minutes))
    }

    /// The number of minutes, which is negative west of UTC.
    #[must_use]
    pub const fn minutes(self) -> i16 {
        self.0
    }
}

impl FromStr for UtcOffset {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let minutes = signed_time(text).ok_or_else(error::<Self>)?;
        Self::from_minutes(minutes)
    }
}

/// The minutes in `+HH:MM` or `-HH:MM`.
fn signed_time(text: &str) -> Option<i16> {
    let (sign, time) = match text.split_at_checked(1)? {
        ("+", time) => (1, time),
        ("-", time) => (-1, time),
        _ => return None,
    };
    let (hours, minutes) = time.split_once(':')?;
    if (hours.len(), minutes.len()) != (2, 2) {
        return None;
    }
    let (hours, minutes) = (whole::<i16>(hours)?, whole::<i16>(minutes)?);
    (minutes < 60).then_some(sign * (hours * 60 + minutes))
}

impl fmt::Display for UtcOffset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let minutes = self.0.unsigned_abs();
        write!(formatter, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

impl Value for UtcOffset {
    const EXPECTED: &'static str = "an offset from UTC, such as `+09:00`";
}
