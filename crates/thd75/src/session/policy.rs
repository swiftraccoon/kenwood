//! How long to wait before each attempt to connect.

use std::time::Duration;

/// The first pause of the default policy.
const DEFAULT_RECONNECT_INITIAL: Duration = Duration::from_secs(1);

/// The longest pause of the default policy.
const DEFAULT_RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Why there is no such [`ReconnectPolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReconnectPolicyError {
    /// The longest pause is too long for the clock of this computer.
    #[error("maximum reconnect delay {maximum_delay:?} cannot form an absolute deadline")]
    UnrepresentableDelay {
        /// The longest pause.
        maximum_delay: Duration,
    },
    /// The first pause is longer than the longest one.
    #[error(
        "initial reconnect delay {initial_delay:?} exceeds maximum reconnect delay {maximum_delay:?}"
    )]
    InitialDelayExceedsMaximum {
        /// The first pause.
        initial_delay: Duration,
        /// The longest pause.
        maximum_delay: Duration,
    },
}

/// How long to wait before each attempt to connect.
///
/// Each pause is twice as long as the one before, up to a limit. The default
/// policy begins with 1 second and goes up to 30 seconds.
///
/// ```
/// use std::time::Duration;
///
/// use kenwood_thd75::session::ReconnectPolicy;
///
/// let mut policy = ReconnectPolicy::default();
/// assert_eq!(policy.next_delay(), Duration::from_secs(1));
/// assert_eq!(policy.next_delay(), Duration::from_secs(2));
/// policy.reset();
/// assert_eq!(policy.next_delay(), Duration::from_secs(1));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// The first pause.
    initial_delay: Duration,
    /// The longest pause.
    maximum_delay: Duration,
    /// The pause that [`Self::next_delay`] returns next.
    current_delay: Duration,
    /// How many pauses were returned since the last reset.
    attempts: u32,
}

impl ReconnectPolicy {
    /// Makes a policy from the first pause and the longest one. Both can be zero.
    ///
    /// # Errors
    ///
    /// Returns [`ReconnectPolicyError::InitialDelayExceedsMaximum`] or
    /// [`ReconnectPolicyError::UnrepresentableDelay`].
    pub fn new(
        initial_delay: Duration,
        maximum_delay: Duration,
    ) -> Result<Self, ReconnectPolicyError> {
        if initial_delay.as_nanos() > maximum_delay.as_nanos() {
            return Err(ReconnectPolicyError::InitialDelayExceedsMaximum {
                initial_delay,
                maximum_delay,
            });
        }
        if std::time::Instant::now()
            .checked_add(maximum_delay)
            .is_none()
        {
            return Err(ReconnectPolicyError::UnrepresentableDelay { maximum_delay });
        }

        Ok(Self {
            initial_delay,
            maximum_delay,
            current_delay: initial_delay,
            attempts: 0,
        })
    }

    /// Returns the first pause.
    #[must_use]
    pub const fn initial_delay(&self) -> Duration {
        self.initial_delay
    }

    /// Returns the longest pause.
    #[must_use]
    pub const fn maximum_delay(&self) -> Duration {
        self.maximum_delay
    }

    /// Returns the pause before the next attempt, and counts the attempt.
    #[must_use]
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.current_delay;
        self.attempts = self.attempts.saturating_add(1);
        self.current_delay = self
            .current_delay
            .checked_mul(2)
            .unwrap_or(self.maximum_delay)
            .min(self.maximum_delay);
        delay
    }

    /// Begins again with the first pause. Call this after a successful attempt.
    pub const fn reset(&mut self) {
        self.current_delay = self.initial_delay;
        self.attempts = 0;
    }

    /// Returns how many attempts were counted since the last
    /// [`reset`](Self::reset).
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: DEFAULT_RECONNECT_INITIAL,
            maximum_delay: DEFAULT_RECONNECT_MAX,
            current_delay: DEFAULT_RECONNECT_INITIAL,
            attempts: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_policy_exponential_backoff() {
        let mut policy = ReconnectPolicy::default();
        let first_delay = policy.next_delay();
        let second_delay = policy.next_delay();
        assert_eq!(
            first_delay, DEFAULT_RECONNECT_INITIAL,
            "the first delay must equal the configured initial delay"
        );
        assert_eq!(
            second_delay,
            DEFAULT_RECONNECT_INITIAL * 2,
            "the second delay must double the initial delay"
        );
    }

    #[test]
    fn reconnect_policy_caps_at_max() -> Result<(), ReconnectPolicyError> {
        let mut policy = ReconnectPolicy::new(Duration::from_secs(1), Duration::from_secs(4))?;
        for expected_delay in [1, 2, 4, 4].map(Duration::from_secs) {
            assert_eq!(
                policy.next_delay(),
                expected_delay,
                "the delay sequence must double and then remain at the ceiling"
            );
        }
        Ok(())
    }

    #[test]
    fn reconnect_policy_reset() {
        let mut policy = ReconnectPolicy::default();
        let _ = policy.next_delay();
        let _ = policy.next_delay();
        assert!(policy.attempts() > 0, "attempts should have advanced");
        policy.reset();
        assert_eq!(
            policy.attempts(),
            0,
            "reset must clear the consecutive-attempt count"
        );
        assert_eq!(
            policy.next_delay(),
            policy.initial_delay(),
            "the first delay after reset must be the configured initial delay"
        );
    }

    #[test]
    fn reconnect_policy_rejects_an_initial_delay_above_its_ceiling() {
        let initial_delay = Duration::from_secs(2);
        let maximum_delay = Duration::from_secs(1);

        assert_eq!(
            ReconnectPolicy::new(initial_delay, maximum_delay),
            Err(ReconnectPolicyError::InitialDelayExceedsMaximum {
                initial_delay,
                maximum_delay,
            }),
            "an invalid delay order must be reported exactly"
        );
    }

    #[test]
    fn reconnect_policy_accepts_equal_delays() -> Result<(), ReconnectPolicyError> {
        let delay = Duration::from_secs(1);
        let mut policy = ReconnectPolicy::new(delay, delay)?;

        assert_eq!(
            policy.initial_delay(),
            delay,
            "the policy must preserve its initial delay"
        );
        assert_eq!(
            policy.maximum_delay(),
            delay,
            "the policy must preserve its maximum delay"
        );
        assert_eq!(
            policy.next_delay(),
            delay,
            "the first delay may equal the ceiling"
        );
        assert_eq!(
            policy.next_delay(),
            delay,
            "equal initial and maximum delays must remain constant"
        );
        Ok(())
    }

    #[test]
    fn reconnect_policy_rejects_an_unrepresentable_timer() {
        assert_eq!(
            ReconnectPolicy::new(Duration::MAX, Duration::MAX),
            Err(ReconnectPolicyError::UnrepresentableDelay {
                maximum_delay: Duration::MAX
            })
        );
    }

    #[test]
    fn reconnect_policy_attempt_count_saturates() {
        let mut policy = ReconnectPolicy {
            attempts: u32::MAX,
            ..ReconnectPolicy::default()
        };

        let _ = policy.next_delay();
        assert_eq!(
            policy.attempts(),
            u32::MAX,
            "the consecutive-attempt count must saturate instead of wrapping"
        );
    }
}
