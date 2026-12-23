//! Connects to a radio again, with a pause before each attempt.

use std::num::NonZeroU32;
use std::time::Duration;

use checked_newtype::checked_integer_traits;

use crate::error::Error;
use crate::radio::{LinkState, Radio};
use crate::session::ReconnectPolicy;
use kenwood_transport::Transport;

/// How many events a receiver holds. The oldest are lost if it reads too
/// slowly.
const EVENT_CAPACITY: usize = 16;

/// Why there is no such [`ReconnectAttemptLimit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReconnectAttemptLimitError {
    /// It is zero, so there would be no attempt.
    #[error("reconnect attempt limit must be at least one")]
    Zero,
}

/// How often one [`RadioLinkRecovery::recover`] tries to connect, at least
/// once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReconnectAttemptLimit(NonZeroU32);

impl ReconnectAttemptLimit {
    /// Takes the number of attempts.
    ///
    /// # Errors
    ///
    /// Returns [`ReconnectAttemptLimitError::Zero`] for 0.
    pub const fn new(maximum_attempts: u32) -> Result<Self, ReconnectAttemptLimitError> {
        let Some(maximum_attempts) = NonZeroU32::new(maximum_attempts) else {
            return Err(ReconnectAttemptLimitError::Zero);
        };
        Ok(Self(maximum_attempts))
    }

    /// Returns the number of attempts.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        self.0.get()
    }
}

impl From<NonZeroU32> for ReconnectAttemptLimit {
    fn from(maximum_attempts: NonZeroU32) -> Self {
        Self(maximum_attempts)
    }
}

checked_integer_traits!(
    ReconnectAttemptLimit,
    u32,
    as_raw,
    ReconnectAttemptLimitError
);

/// What [`RadioLinkRecovery::recover`] does at the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    /// The connection is lost, and the attempts begin.
    Lost,
    /// There is a pause, and then an attempt.
    Reconnecting {
        /// The number of the attempt, from 1.
        attempt: u32,
        /// The pause before it.
        next_delay: Duration,
    },
    /// The radio answers again.
    Restored,
    /// The last attempt has failed.
    GaveUp {
        /// How many there were.
        attempts: u32,
    },
}

/// A radio, and what is needed to connect to it again.
///
/// Send commands through [`radio`](Self::radio). If one of them fails, call
/// [`recover`](Self::recover), and then send it again yourself.
///
/// ```no_run
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// use kenwood_thd75::Radio;
/// use kenwood_thd75::session::{
///     RadioLinkRecovery, ReconnectAttemptLimit, ReconnectPolicy,
/// };
/// use kenwood_thd75::transport::SerialTransport;
///
/// let radio = Radio::new(SerialTransport::open("/dev/ttyACM0")?);
/// let limit = ReconnectAttemptLimit::new(5)?;
/// let mut recovery = RadioLinkRecovery::new(radio, ReconnectPolicy::default(), limit);
///
/// if recovery.radio().get_firmware_version().await.is_err() {
///     recovery.recover().await?;
/// }
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct RadioLinkRecovery<T: Transport> {
    radio: Radio<T>,
    policy: ReconnectPolicy,
    attempt_limit: ReconnectAttemptLimit,
    events_tx: tokio::sync::broadcast::Sender<LinkEvent>,
}

impl<T: Transport> RadioLinkRecovery<T> {
    /// Takes a radio, the pauses, and the limit for each
    /// [`recover`](Self::recover).
    #[must_use]
    pub fn new(
        radio: Radio<T>,
        policy: ReconnectPolicy,
        attempt_limit: ReconnectAttemptLimit,
    ) -> Self {
        let (events_tx, _) = tokio::sync::broadcast::channel(EVENT_CAPACITY);
        Self {
            radio,
            policy,
            attempt_limit,
            events_tx,
        }
    }

    /// Returns how often one [`recover`](Self::recover) tries to connect.
    #[must_use]
    pub const fn attempt_limit(&self) -> ReconnectAttemptLimit {
        self.attempt_limit
    }

    /// Returns a receiver of the events from now on.
    ///
    /// It holds 16 events. If more come before you read them, the oldest are lost.
    #[must_use]
    pub fn events(&self) -> tokio::sync::broadcast::Receiver<LinkEvent> {
        self.events_tx.subscribe()
    }

    /// Returns the radio, to send commands.
    pub const fn radio(&mut self) -> &mut Radio<T> {
        &mut self.radio
    }

    /// Returns the radio alone.
    #[must_use]
    pub fn into_inner(self) -> Radio<T> {
        self.radio
    }

    /// Connects to the radio again if the connection is lost.
    ///
    /// It is lost if [`Radio::link_state`] is [`LinkState::Down`]; otherwise this
    /// does nothing. Each attempt, also the first, is a pause and then a
    /// [`Radio::reconnect`]. The pause is the [next
    /// one](ReconnectPolicy::next_delay) of the policy. It begins again with the
    /// first one after a success, but not after a failure.
    ///
    /// # Errors
    ///
    /// Returns the error of the last attempt that the limit allows.
    pub async fn recover(&mut self) -> Result<(), Error> {
        if *self.radio.link_state().borrow() != LinkState::Down {
            return Ok(());
        }
        self.emit(LinkEvent::Lost);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let next_delay = self.policy.next_delay();
            self.emit(LinkEvent::Reconnecting {
                attempt,
                next_delay,
            });
            let deadline = tokio::time::Instant::now().checked_add(next_delay).ok_or(
                crate::error::ValidationError::UnrepresentableDuration {
                    duration: next_delay,
                },
            )?;
            tokio::time::sleep_until(deadline).await;
            match self.radio.reconnect().await {
                Ok(()) => {
                    self.policy.reset();
                    self.emit(LinkEvent::Restored);
                    return Ok(());
                }
                Err(e) if attempt >= self.attempt_limit.as_raw() => {
                    self.emit(LinkEvent::GaveUp { attempts: attempt });
                    return Err(e);
                }
                Err(e) => {
                    tracing::warn!(attempt, error = %e, "reconnect attempt failed");
                }
            }
        }
    }

    fn emit(&self, event: LinkEvent) {
        // An error only says that nobody listens.
        let _ = self.events_tx.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_attempt_limit_rejects_zero_exactly() {
        assert_eq!(
            ReconnectAttemptLimit::new(0),
            Err(ReconnectAttemptLimitError::Zero),
            "zero must be rejected rather than clamped"
        );
    }

    #[test]
    fn attempt_limit_preserves_nonzero_values() -> Result<(), ReconnectAttemptLimitError> {
        assert_eq!(
            ReconnectAttemptLimit::new(1)?.as_raw(),
            1,
            "the smallest valid limit must be preserved"
        );
        assert_eq!(
            ReconnectAttemptLimit::new(u32::MAX)?.as_raw(),
            u32::MAX,
            "the largest representable limit must be preserved"
        );
        Ok(())
    }

    #[test]
    fn reconnect_attempt_limit_converts_from_nonzero_without_validation() {
        let limit = ReconnectAttemptLimit::from(NonZeroU32::MIN);
        assert_eq!(
            limit.as_raw(),
            1,
            "conversion from a nonzero integer must preserve its value"
        );
    }
}
