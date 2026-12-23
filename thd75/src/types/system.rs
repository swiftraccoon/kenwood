//! The clock of the radio, and what a reset and the USB connection do.
//!
//! The settings of the system menus stand in [`settings`](super::settings).
//!
//! # Reset
//!
//! Menu 999, or `[F]` while the radio is switched on:
//!
//! | Reset | Clears |
//! |-------|--------|
//! | VFO | the VFO and its settings |
//! | Partial | all but the memory channels and the DTMF memories |
//! | Full | everything but date and time |
//!
//! After a full reset, `[PF2]` while the radio is switched on turns the voice
//! guidance on.
//!
//! # USB
//!
//! Menu 980 chooses what the radio is for a computer: a serial port with an
//! audio device (`COM+AF/IF Output`, default) or a drive with the microSD card
//! (`Mass Storage`). It is a USB 2.0 device of the classes CDC, ADC 1.0 and
//! MSC, and does not work at a hub.
//!
//! Menu 991 shows the firmware version. An update comes over USB.
use std::{fmt, str::FromStr};

use crate::error::ValidationError;

/// What the command `RT` answers while the clock is not set.
pub const RADIO_CLOCK_UNAVAILABLE_WIRE: &str = "------------";

/// Date and time of the radio, 2000 to 2099, without a time zone.
///
/// The command `RT` has it as twelve digits, `YYMMDDHHmmss`; `TryFrom` and
/// `FromStr` read them. `Display` writes `2026-03-05 14:07:09`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RadioDateTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl RadioDateTime {
    /// Checks a date and time.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidRadioDateTime`] for a year outside 2000 to 2099
    /// and for a date or time that does not exist.
    pub fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<Self, ValidationError> {
        let value = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
        if !(2000..=2099).contains(&year) {
            return Err(Self::invalid(value, "year must be in 2000-2099"));
        }
        if !(1..=12).contains(&month) {
            return Err(Self::invalid(value, "month must be 01-12"));
        }
        let maximum_day = days_in_month(year, month);
        if day == 0 || day > maximum_day {
            return Err(Self::invalid(
                value,
                "day is outside the valid range for the month",
            ));
        }
        if hour > 23 {
            return Err(Self::invalid(value, "hour must be 00-23"));
        }
        if minute > 59 {
            return Err(Self::invalid(value, "minute must be 00-59"));
        }
        if second > 59 {
            return Err(Self::invalid(value, "second must be 00-59"));
        }

        Ok(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        })
    }

    /// The year, 2000 to 2099.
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

    /// The second, 0 to 59.
    #[must_use]
    pub const fn second(self) -> u8 {
        self.second
    }

    /// The twelve digits of the command `RT`.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        let wire_year = self.year - 2000;
        format!(
            "{wire_year:02}{:02}{:02}{:02}{:02}{:02}",
            self.month, self.day, self.hour, self.minute, self.second
        )
    }

    const fn invalid(value: String, detail: &'static str) -> ValidationError {
        ValidationError::InvalidRadioDateTime { value, detail }
    }
}

impl TryFrom<&str> for RadioDateTime {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        if value.len() != 12
            || !value.is_ascii()
            || !value.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(Self::invalid(
                value.to_owned(),
                "expected exactly 12 ASCII digits in YYMMDDHHmmss format",
            ));
        }

        let mut pairs = value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| two_decimal_digits(pair));
        let Some(Some(year)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing year"));
        };
        let Some(Some(month)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing month"));
        };
        let Some(Some(day)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing day"));
        };
        let Some(Some(hour)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing hour"));
        };
        let Some(Some(minute)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing minute"));
        };
        let Some(Some(second)) = pairs.next() else {
            return Err(Self::invalid(value.to_owned(), "missing second"));
        };

        Self::new(2000 + u16::from(year), month, day, hour, minute, second).map_err(|error| {
            let detail = match error {
                ValidationError::InvalidRadioDateTime { detail, .. } => detail,
                _ => "invalid radio date/time",
            };
            Self::invalid(value.to_owned(), detail)
        })
    }
}

impl TryFrom<String> for RadioDateTime {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

impl FromStr for RadioDateTime {
    type Err = ValidationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value)
    }
}

impl fmt::Display for RadioDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Answer to the command `RT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RadioClock {
    /// Date and time.
    DateTime(RadioDateTime),
    /// The clock is not set: the radio answered [`RADIO_CLOCK_UNAVAILABLE_WIRE`].
    Unavailable,
}

impl RadioClock {
    /// Date and time, `None` while the clock is not set.
    #[must_use]
    pub const fn date_time(self) -> Option<RadioDateTime> {
        match self {
            Self::DateTime(value) => Some(value),
            Self::Unavailable => None,
        }
    }

    /// The twelve characters of the command `RT`.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        match self {
            Self::DateTime(value) => value.to_wire_string(),
            Self::Unavailable => RADIO_CLOCK_UNAVAILABLE_WIRE.to_owned(),
        }
    }
}

impl From<RadioDateTime> for RadioClock {
    fn from(value: RadioDateTime) -> Self {
        Self::DateTime(value)
    }
}

impl TryFrom<&str> for RadioClock {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        if value == RADIO_CLOCK_UNAVAILABLE_WIRE {
            Ok(Self::Unavailable)
        } else {
            RadioDateTime::try_from(value).map(Self::DateTime)
        }
    }
}

impl TryFrom<String> for RadioClock {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

impl FromStr for RadioClock {
    type Err = ValidationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value)
    }
}

impl fmt::Display for RadioClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DateTime(value) => value.fmt(f),
            Self::Unavailable => f.write_str("unavailable"),
        }
    }
}

fn two_decimal_digits(bytes: &[u8]) -> Option<u8> {
    let [tens, ones] = bytes else {
        return None;
    };
    Some((tens - b'0') * 10 + (ones - b'0'))
}

const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

const fn is_leap_year(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

#[cfg(test)]
mod tests {
    use super::{RADIO_CLOCK_UNAVAILABLE_WIRE, RadioClock, RadioDateTime};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn valid_wire_value_round_trips() -> TestResult {
        let value = RadioDateTime::try_from("240229235959")?;
        assert_eq!(value.year(), 2024);
        assert_eq!(value.month(), 2);
        assert_eq!(value.day(), 29);
        assert_eq!(value.hour(), 23);
        assert_eq!(value.minute(), 59);
        assert_eq!(value.second(), 59);
        assert_eq!(value.to_wire_string(), "240229235959");
        assert_eq!(value.to_string(), "2024-02-29 23:59:59");
        Ok(())
    }

    #[test]
    fn invalid_calendar_values_are_rejected() {
        for value in [
            "230229235959",
            "241332000000",
            "240431000000",
            "240101240000",
            "240101006000",
            "240101000060",
        ] {
            assert!(RadioDateTime::try_from(value).is_err(), "accepted {value}");
        }
    }

    #[test]
    fn wire_shape_is_exact() {
        for value in [
            "",
            "24010100000",
            "2401010000000",
            "24010100000x",
            "------------ ",
        ] {
            assert!(
                RadioDateTime::try_from(value).is_err(),
                "accepted {value:?}"
            );
        }
    }

    #[test]
    fn unavailable_sentinel_is_exact() -> TestResult {
        let unavailable = RadioClock::try_from(RADIO_CLOCK_UNAVAILABLE_WIRE)?;
        assert_eq!(unavailable, RadioClock::Unavailable);
        assert_eq!(unavailable.to_wire_string(), RADIO_CLOCK_UNAVAILABLE_WIRE);
        assert_eq!(unavailable.to_string(), "unavailable");
        assert!(RadioClock::try_from("-----------").is_err());
        assert!(RadioClock::try_from("-------------").is_err());
        Ok(())
    }
}
