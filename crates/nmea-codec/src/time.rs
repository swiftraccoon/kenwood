//! Time of day and date.

use std::fmt;

/// A time of day in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcTime {
    hour: u8,
    minute: u8,
    second: u8,
    millisecond: u16,
}

impl UtcTime {
    /// Read `hhmmss` with or without a fraction.
    pub(crate) fn from_field(text: &str) -> Option<Self> {
        let (clock, fraction) = text.split_once('.').unwrap_or((text, "0"));
        let [hour, minute, second] = pairs(clock)?;
        if hour > 23
            || minute > 59
            || second > 60
            || fraction.is_empty()
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        Some(Self {
            hour,
            minute,
            second,
            millisecond: [100, 10, 1]
                .into_iter()
                .zip(fraction.bytes())
                .map(|(place, digit)| place * u16::from(digit - b'0'))
                .sum(),
        })
    }

    /// The hour, 0 to 23.
    #[must_use]
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, 0 to 59.
    #[must_use]
    pub const fn minute(self) -> u8 {
        self.minute
    }

    /// The second, 0 to 59, or 60 in a leap second.
    #[must_use]
    pub const fn second(self) -> u8 {
        self.second
    }

    /// The millisecond, 0 to 999. Finer digits of a sentence are left out.
    #[must_use]
    pub const fn millisecond(self) -> u16 {
        self.millisecond
    }
}

/// Writes hours, minutes and seconds: `12:35:19`.
impl fmt::Display for UtcTime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:02}:{:02}:{:02}",
            self.hour, self.minute, self.second
        )
    }
}

/// A date in UTC.
///
/// A sentence has two digits of the year. The years 80 to 99 are read as 1980
/// to 1999, because GPS began in 1980.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcDate {
    year: u16,
    month: u8,
    day: u8,
}

impl UtcDate {
    /// Read `ddmmyy`.
    pub(crate) fn from_field(text: &str) -> Option<Self> {
        let [day, month, year] = pairs(text)?;
        let year = u16::from(year) + if year < 80 { 2000 } else { 1900 };
        ((1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day))
            .then_some(Self { year, month, day })
    }

    /// The year, 1980 to 2079.
    #[must_use]
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, 1 to 12.
    #[must_use]
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, 1 to 31.
    #[must_use]
    pub const fn day(self) -> u8 {
        self.day
    }
}

/// Writes year, month and day: `2026-03-23`.
impl fmt::Display for UtcDate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

/// Six digits as three numbers.
fn pairs(text: &str) -> Option<[u8; 3]> {
    let ([first, second, third], []) = text.as_bytes().as_chunks::<2>() else {
        return None;
    };
    Some([number(*first)?, number(*second)?, number(*third)?])
}

const fn number([tens, ones]: [u8; 2]) -> Option<u8> {
    if tens.is_ascii_digit() && ones.is_ascii_digit() {
        Some((tens - b'0') * 10 + (ones - b'0'))
    } else {
        None
    }
}

/// The days of a month from 1980 to 2079. The one century in between, 2000, was
/// a leap year.
const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
