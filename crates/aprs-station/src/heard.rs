//! The stations that a gateway has heard.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

/// What a full list does with one more station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhenFull {
    /// It forgets the oldest one. This is for stations that must have been heard:
    /// the gateway then transmits less, not more.
    ForgetOldest,
    /// It counts every station as heard for the time of the list. This is for
    /// stations that must not have been heard.
    MatchAll,
}

/// The names of stations, with their SSIDs, that were heard within a time. The
/// case of the letters does not matter.
#[derive(Debug)]
pub(crate) struct HeardStations {
    last_heard: HashMap<String, Instant>,
    limit: NonZeroUsize,
    max_age: Duration,
    when_full: WhenFull,
    /// When every station began to count as heard.
    all_since: Option<Instant>,
}

impl HeardStations {
    pub(crate) fn new(limit: NonZeroUsize, max_age: Duration, when_full: WhenFull) -> Self {
        Self {
            last_heard: HashMap::new(),
            limit,
            max_age,
            when_full,
            all_since: None,
        }
    }

    pub(crate) fn record(&mut self, name: &str, now: Instant) {
        self.remove_old(now);
        let name = name.to_ascii_uppercase();
        if self.last_heard.len() >= self.limit.get() && !self.last_heard.contains_key(&name) {
            match self.when_full {
                WhenFull::ForgetOldest => self.remove_oldest(),
                WhenFull::MatchAll => {
                    self.all_since = Some(now);
                    return;
                }
            }
        }
        let _earlier = self.last_heard.insert(name, now);
    }

    pub(crate) fn contains(&self, name: &str, now: Instant) -> bool {
        self.all_since.is_some_and(|since| self.is_new(since, now))
            || self
                .last_heard
                .get(&name.to_ascii_uppercase())
                .is_some_and(|heard| self.is_new(*heard, now))
    }

    fn is_new(&self, heard: Instant, now: Instant) -> bool {
        now.saturating_duration_since(heard) < self.max_age
    }

    fn remove_old(&mut self, now: Instant) {
        let max_age = self.max_age;
        self.last_heard
            .retain(|_, heard| now.saturating_duration_since(*heard) < max_age);
    }

    fn remove_oldest(&mut self) {
        let oldest = self
            .last_heard
            .iter()
            .min_by_key(|(_, heard)| *heard)
            .map(|(name, _)| name.clone());
        if let Some(oldest) = oldest {
            let _removed = self.last_heard.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_list_forgets_the_oldest_station_or_matches_all_of_them() {
        const NANOSECOND: Duration = Duration::from_nanos(1);
        let limit = const { NonZeroUsize::new(2).unwrap() };
        let max_age = Duration::from_secs(10);
        let first = Instant::now();
        let third = first + 2 * NANOSECOND;
        let just_before = first + max_age + NANOSECOND;

        for (when_full, unknown_matches) in
            [(WhenFull::ForgetOldest, false), (WhenFull::MatchAll, true)]
        {
            let mut heard = HeardStations::new(limit, max_age, when_full);
            heard.record("first", first);
            heard.record("second", first + NANOSECOND);
            heard.record("SECOND", first + NANOSECOND);
            assert!(heard.contains("First", third), "{when_full:?}: two fit");
            assert!(!heard.contains("other", third), "{when_full:?}: two fit");

            heard.record("third", third);
            for (name, expected) in [
                ("first", unknown_matches),
                ("third", true),
                ("other", unknown_matches),
            ] {
                assert_eq!(
                    heard.contains(name, just_before),
                    expected,
                    "{when_full:?}: {name} within the time"
                );
                assert!(
                    !heard.contains(name, third + max_age),
                    "{when_full:?}: {name} after the time"
                );
            }
        }
    }
}
