use std::hash::{BuildHasher as _, RandomState};
use std::time::Duration;

/// How long to wait before the next attempt to connect.
///
/// Each wait is random and shorter than a limit, so that recorders that lost a
/// server at the same moment do not come back at the same moment. The limit is
/// one second for the first wait and doubles with each one up to 60 seconds.
///
/// ```
/// use std::time::Duration;
///
/// use recorder_core::Backoff;
///
/// let mut backoff = Backoff::default();
/// assert!(backoff.next_delay() < Duration::from_secs(1));
/// assert!(backoff.next_delay() < Duration::from_secs(2));
/// // A connection that lasted: the next loss begins with short waits again.
/// backoff.session_ended(Duration::from_secs(3600));
/// assert!(backoff.next_delay() < Duration::from_secs(1));
/// ```
#[derive(Debug, Default)]
pub struct Backoff {
    /// The waits since the last session that lasted.
    waits: u32,
}

impl Backoff {
    /// How long a session has to last for the waits to begin again with short
    /// ones.
    pub const STABLE_SESSION: Duration = Duration::from_secs(60);

    /// The next wait, in whole milliseconds. It can be zero.
    pub fn next_delay(&mut self) -> Duration {
        let limit = self.limit_ms();
        self.waits = self.waits.saturating_add(1);
        Duration::from_millis(random() % limit)
    }

    /// Take note of a session that ended after `lasted`.
    ///
    /// One of [`Self::STABLE_SESSION`] or longer sets the limit back to one
    /// second. A shorter one changes nothing: a server that accepts a
    /// connection and drops it again gets the same waits as one that refuses.
    pub fn session_ended(&mut self, lasted: Duration) {
        if lasted >= Self::STABLE_SESSION {
            self.waits = 0;
        }
    }

    /// The limit of the next wait in milliseconds.
    fn limit_ms(&self) -> u64 {
        // The seventh limit would be 64 seconds.
        (1_000 << self.waits.min(6)).min(60_000)
    }
}

/// A random number: the hash of nothing, by a hasher with new random keys.
fn random() -> u64 {
    RandomState::new().hash_one(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_limit_doubles_up_to_a_minute() {
        let limits = [
            1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000, 60_000,
        ];
        for (waits, limit) in (0_u32..).zip(limits) {
            assert_eq!(
                Backoff { waits }.limit_ms(),
                limit,
                "limit after {waits} waits"
            );
        }
        assert_eq!(
            Backoff { waits: u32::MAX }.limit_ms(),
            60_000,
            "a server that never answers"
        );
    }

    #[test]
    fn every_wait_is_shorter_than_its_limit() {
        for _ in 0..200 {
            let mut backoff = Backoff::default();
            for _ in 0..9 {
                let limit = Duration::from_millis(backoff.limit_ms());
                let delay = backoff.next_delay();
                assert!(delay < limit, "{delay:?} is not shorter than {limit:?}");
            }
        }
    }

    #[test]
    fn recorders_that_fail_together_wait_for_different_times() {
        let first_waits: HashSet<Duration> =
            (0..100).map(|_| Backoff::default().next_delay()).collect();
        assert!(
            first_waits.len() > 10,
            "100 first waits out of 1000 possible ones: {first_waits:?}"
        );
    }

    #[test]
    fn only_a_session_that_lasted_sets_the_limit_back() {
        let mut backoff = Backoff { waits: 4 };
        backoff.session_ended(Duration::from_millis(59_999));
        assert_eq!(backoff.limit_ms(), 16_000, "after a short session");
        backoff.session_ended(Duration::from_secs(60));
        assert_eq!(backoff.limit_ms(), 1_000, "after a session that lasted");
    }
}
