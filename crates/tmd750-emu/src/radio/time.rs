//! Time as the unit's timers count it.

use std::time::Duration;

/// Timer counts in one second. The firmware takes 9,280,000 counts of its main
/// timer for a tenth of a second.
pub(super) const COUNTS_PER_SECOND: u64 = 92_800_000;

/// Timer counts in one millisecond.
pub(super) const COUNTS_PER_MILLISECOND: u64 = COUNTS_PER_SECOND / 1_000;

const NANOSECONDS_PER_SECOND: u128 = 1_000_000_000;

/// Timer counts in `duration`, rounded down.
pub(super) fn counts(duration: Duration) -> u64 {
    let counts = duration.as_nanos() * u128::from(COUNTS_PER_SECOND) / NANOSECONDS_PER_SECOND;
    u64::try_from(counts).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_become_counts() {
        assert_eq!(counts(Duration::ZERO), 0, "nothing");
        assert_eq!(counts(Duration::from_millis(100)), 9_280_000, "a tenth");
        assert_eq!(
            counts(Duration::from_millis(1)),
            COUNTS_PER_MILLISECOND,
            "a millisecond"
        );
        assert_eq!(counts(Duration::from_nanos(10)), 0, "less than one count");
        assert_eq!(counts(Duration::from_nanos(11)), 1, "one count");
        assert_eq!(counts(Duration::MAX), u64::MAX, "more than fits");
    }
}
