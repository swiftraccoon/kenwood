//! Clock that is printed before a line.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

const MINUTES_PER_DAY: i16 = 24 * 60;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// Fixed distance of a clock from UTC in whole minutes, positive to the east.
///
/// The distance is less than 15 hours in either direction. Time zones reach
/// from 12 hours behind UTC to 14 hours ahead of it.
///
/// Text forms are `+05:30`, `+0530` and, for whole hours, `+5`. The sign may be
/// missing from a positive offset.
///
/// ```
/// use cli_console::UtcOffset;
/// let offset: UtcOffset = "-0800".parse()?;
/// assert_eq!(offset.minutes(), -480);
/// assert_eq!(offset.to_string(), "-08:00");
/// # Ok::<(), cli_console::OffsetError>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcOffset {
    minutes: i16,
}

impl UtcOffset {
    /// UTC itself.
    pub const UTC: Self = Self { minutes: 0 };

    /// Offset of `minutes`, positive to the east of UTC.
    ///
    /// # Errors
    ///
    /// Returns [`OffsetError::Hours`] for 15 hours or more in either direction.
    pub const fn from_minutes(minutes: i16) -> Result<Self, OffsetError> {
        let hours = minutes.unsigned_abs() / 60;
        if hours > OffsetError::MAXIMUM_HOURS {
            return Err(OffsetError::Hours(hours));
        }
        Ok(Self { minutes })
    }

    /// Whole minutes, positive to the east of UTC.
    #[must_use]
    pub const fn minutes(self) -> i16 {
        self.minutes
    }
}

impl fmt::Display for UtcOffset {
    /// Writes the form `+HH:MM`, which [`FromStr`] reads back.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.minutes < 0 { '-' } else { '+' };
        let minutes = self.minutes.unsigned_abs();
        write!(formatter, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

impl FromStr for UtcOffset {
    type Err = OffsetError;

    /// Reads `+HH:MM`, `+HHMM` or `+H`; see [`UtcOffset`].
    fn from_str(text: &str) -> Result<Self, OffsetError> {
        let west = text.strip_prefix('-');
        let digits = west.or_else(|| text.strip_prefix('+')).unwrap_or(text);
        // Without a colon, the last two of three or four digits are minutes.
        let split = digits.len().checked_sub(2).filter(|hours| *hours > 0);
        let (hours, minutes) = digits
            .split_once(':')
            .or_else(|| digits.split_at_checked(split?))
            .unwrap_or((digits, "0"));
        let (hours, minutes) = (number(hours)?, number(minutes)?);
        if hours > OffsetError::MAXIMUM_HOURS {
            return Err(OffsetError::Hours(hours));
        }
        if minutes > 59 {
            return Err(OffsetError::Minutes(minutes));
        }
        let minutes = i16::try_from(hours * 60 + minutes).map_err(|_| OffsetError::Hours(hours))?;
        Self::from_minutes(if west.is_some() { -minutes } else { minutes })
    }
}

/// Unsigned number of decimal digits only.
fn number(digits: &str) -> Result<u16, OffsetError> {
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        digits.parse().map_err(|_| OffsetError::Syntax)
    } else {
        Err(OffsetError::Syntax)
    }
}

/// Reason why a number or text is no [`UtcOffset`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OffsetError {
    /// The text has none of the accepted forms.
    #[error("use a signed UTC offset such as +05:30 or -0800")]
    Syntax,
    /// The hours are above 14.
    #[error("UTC offset hours {0} are outside 0 through 14")]
    Hours(u16),
    /// The minutes beside the hours are above 59.
    #[error("UTC offset minutes {0} are outside 0 through 59")]
    Minutes(u16),
}

impl OffsetError {
    const MAXIMUM_HOURS: u16 = 14;
}

/// Time of day on a clock with a fixed offset, displayed as `[HH:MM:SS]`.
///
/// ```
/// use std::time::{Duration, SystemTime};
/// use cli_console::{Timestamp, UtcOffset};
/// let time = SystemTime::UNIX_EPOCH + Duration::from_secs(3_723);
/// assert_eq!(Timestamp::new(time, UtcOffset::UTC).to_string(), "[01:02:03]");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Timestamp {
    second_of_day: u64,
}

impl Timestamp {
    /// What a clock with this offset shows at `time`.
    ///
    /// Every time before 1970 reads as the start of 1970 in UTC.
    #[must_use]
    pub fn new(time: SystemTime, offset: UtcOffset) -> Self {
        let utc = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        let east = offset.minutes.rem_euclid(MINUTES_PER_DAY).unsigned_abs();
        Self {
            second_of_day: (utc.as_secs() + u64::from(east) * 60) % SECONDS_PER_DAY,
        }
    }

    /// What a clock with this offset shows now, by the system time.
    #[must_use]
    pub fn now(offset: UtcOffset) -> Self {
        Self::new(SystemTime::now(), offset)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.second_of_day;
        write!(
            formatter,
            "[{:02}:{:02}:{:02}]",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn offsets_are_read_in_every_documented_form() -> TestResult {
        for (text, minutes) in [
            ("+05:30", 330),
            ("-08:00", -480),
            ("+0530", 330),
            ("-0800", -480),
            ("+530", 330),
            ("+5", 5 * 60),
            ("-11", -11 * 60),
            ("03:00", 3 * 60),
            ("+14:59", 14 * 60 + 59),
            ("+00:00", 0),
            ("-00:00", 0),
        ] {
            let offset: UtcOffset = text.parse()?;
            assert_eq!(offset.minutes(), minutes, "{text}");
            assert_eq!(offset.to_string().parse(), Ok(offset), "{text}");
        }
        Ok(())
    }

    #[test]
    fn other_texts_and_numbers_are_no_offsets() {
        for (text, error) in [
            ("", OffsetError::Syntax),
            ("+", OffsetError::Syntax),
            ("+05:", OffsetError::Syntax),
            (":30", OffsetError::Syntax),
            ("++5", OffsetError::Syntax),
            ("+-5", OffsetError::Syntax),
            ("+05:+30", OffsetError::Syntax),
            ("UTC", OffsetError::Syntax),
            ("999999:00", OffsetError::Syntax),
            ("+15:00", OffsetError::Hours(15)),
            ("-1500", OffsetError::Hours(15)),
            ("+02:60", OffsetError::Minutes(60)),
        ] {
            assert_eq!(text.parse::<UtcOffset>(), Err(error), "{text:?}");
        }
        assert_eq!(
            UtcOffset::from_minutes(-15 * 60),
            Err(OffsetError::Hours(15)),
            "numbers have the same limit as text"
        );
        assert_eq!(
            UtcOffset::from_minutes(i16::MIN),
            Err(OffsetError::Hours(546)),
            "the smallest number has no positive counterpart"
        );
    }

    #[test]
    fn text_that_is_not_ascii_is_an_error_and_no_panic() {
        // The place where hours and minutes would be divided is inside a
        // character of two bytes.
        for text in ["\u{e9}5", "+\u{e9}\u{e9}", "1\u{e9}2"] {
            assert_eq!(
                text.parse::<UtcOffset>(),
                Err(OffsetError::Syntax),
                "{text:?}"
            );
        }
    }

    #[test]
    fn clocks_show_the_time_of_day_at_their_offset() -> TestResult {
        for (seconds, offset, clock) in [
            (3_723, "+00:00", "[01:02:03]"),
            (86_399, "+00:00", "[23:59:59]"),
            (86_400, "+00:00", "[00:00:00]"),
            (3_723, "+05:30", "[06:32:03]"),
            // The day before and the day after.
            (3_723, "-08:00", "[17:02:03]"),
            (80_000, "+14:00", "[12:13:20]"),
        ] {
            let time = UNIX_EPOCH + Duration::from_secs(seconds);
            let shown = Timestamp::new(time, offset.parse()?).to_string();
            assert_eq!(shown, clock, "{seconds} seconds at {offset}");
        }
        Ok(())
    }

    #[test]
    fn a_time_before_1970_reads_as_its_start() {
        let early = UNIX_EPOCH - Duration::from_secs(10);
        let shown = Timestamp::new(early, UtcOffset::UTC).to_string();
        assert_eq!(shown, "[00:00:00]", "ten seconds before 1970");
    }
}
