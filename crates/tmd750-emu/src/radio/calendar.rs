//! The clock of the radio, which the operation panel keeps.

use super::time::COUNTS_PER_SECOND;

/// Date and time as the panel tells them: the year since 2000, month, day,
/// hour, minute and second.
pub(super) type DateTime = [u8; 6];

/// Days of a month, for the years 2000 to 2099.
const fn days_in(year: u8, month: u8) -> u8 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        _ => 31,
    }
}

/// A clock that goes with the unit's time.
#[derive(Debug, Clone)]
pub(super) struct Calendar {
    reading: DateTime,
    /// When the reading was reached.
    since: u64,
}

impl Calendar {
    /// A clock that shows the first second of 2026 at `now`.
    pub(super) const fn new(now: u64) -> Self {
        Self {
            reading: [26, 1, 1, 0, 0, 0],
            since: now,
        }
    }

    /// The date and time.
    pub(super) const fn reading(&self) -> DateTime {
        self.reading
    }

    /// Set the clock.
    pub(super) const fn set(&mut self, reading: DateTime, now: u64) {
        self.reading = reading;
        self.since = now;
    }

    /// When the next second begins.
    pub(super) const fn next_second(&self) -> u64 {
        self.since + COUNTS_PER_SECOND
    }

    /// Follow the time, and tell whether a new minute has begun.
    pub(super) const fn follow(&mut self, now: u64) -> bool {
        let mut new_minute = false;
        while self.next_second() <= now {
            self.since += COUNTS_PER_SECOND;
            self.reading = after(self.reading);
            new_minute |= self.reading[5] == 0;
        }
        new_minute
    }
}

/// The reading one second later.
const fn after([year, month, day, hour, minute, second]: DateTime) -> DateTime {
    if second < 59 {
        [year, month, day, hour, minute, second + 1]
    } else if minute < 59 {
        [year, month, day, hour, minute + 1, 0]
    } else if hour < 23 {
        [year, month, day, hour + 1, 0, 0]
    } else if day < days_in(year, month) {
        [year, month, day + 1, 0, 0, 0]
    } else if month < 12 {
        [year, month + 1, 1, 0, 0, 0]
    } else {
        [(year + 1) % 100, 1, 1, 0, 0, 0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_carry_into_every_field() {
        let cases = [
            ([26, 1, 1, 0, 0, 0], [26, 1, 1, 0, 0, 1]),
            ([26, 1, 1, 0, 0, 59], [26, 1, 1, 0, 1, 0]),
            ([26, 1, 1, 0, 59, 59], [26, 1, 1, 1, 0, 0]),
            ([26, 1, 31, 23, 59, 59], [26, 2, 1, 0, 0, 0]),
            ([26, 2, 28, 23, 59, 59], [26, 3, 1, 0, 0, 0]),
            ([28, 2, 28, 23, 59, 59], [28, 2, 29, 0, 0, 0]),
            ([28, 2, 29, 23, 59, 59], [28, 3, 1, 0, 0, 0]),
            ([26, 4, 30, 23, 59, 59], [26, 5, 1, 0, 0, 0]),
            ([26, 12, 31, 23, 59, 59], [27, 1, 1, 0, 0, 0]),
            ([99, 12, 31, 23, 59, 59], [0, 1, 1, 0, 0, 0]),
        ];
        for (before, expected) in cases {
            assert_eq!(after(before), expected, "one second after {before:?}");
        }
    }

    #[test]
    fn a_clock_goes_with_the_time_and_tells_new_minutes() {
        let mut clock = Calendar::new(5);
        assert!(!clock.follow(5 + 59 * COUNTS_PER_SECOND), "same minute");
        assert_eq!(clock.reading(), [26, 1, 1, 0, 0, 59], "59 seconds");
        assert!(!clock.follow(4 + 60 * COUNTS_PER_SECOND), "one count early");
        assert!(clock.follow(5 + 60 * COUNTS_PER_SECOND), "a new minute");
        assert_eq!(clock.reading(), [26, 1, 1, 0, 1, 0], "one minute");
        clock.set([30, 6, 15, 12, 0, 58], 7);
        assert_eq!(clock.next_second(), 7 + COUNTS_PER_SECOND, "from there");
        assert!(clock.follow(7 + 3 * COUNTS_PER_SECOND), "over the minute");
        assert_eq!(clock.reading(), [30, 6, 15, 12, 1, 1], "set and gone on");
    }
}
