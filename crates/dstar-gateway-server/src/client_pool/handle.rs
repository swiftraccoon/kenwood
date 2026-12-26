//! A client of an endpoint, and the limit of the packets that it gets.

use std::net::SocketAddr;
use std::time::Instant;

use dstar_gateway_core::ServerSessionCore;
use dstar_gateway_core::types::{Module, ProtocolKind};

use crate::reflector::AccessPolicy;

use super::FrameRate;

/// Voice packets that a client can get at once by default: those of a second.
pub const DEFAULT_TX_BUDGET_MAX_TOKENS: u32 = 60;

/// Voice packets per second that a client gets at most by default: 60. A stream
/// has up to 53, counting its repeated headers.
pub const DEFAULT_TX_BUDGET_REFILL_PER_SEC: FrameRate = match FrameRate::new(60.0) {
    Ok(rate) => rate,
    Err(_) => unreachable!(),
};

/// Limits how many packets go to a client.
///
/// A packet takes a token, and is dropped if there is none. The bucket is full
/// at first and then gets tokens at a [`FrameRate`]. It does not read a clock:
/// the caller gives the time, and one before the last adds nothing.
///
/// ```
/// use std::time::{Duration, Instant};
///
/// use dstar_gateway_server::{FrameRate, TokenBucket};
///
/// let start = Instant::now();
/// let mut bucket = TokenBucket::new(2, FrameRate::new(1.0)?, start);
/// assert!(bucket.try_consume(start, 2));
/// assert!(!bucket.try_consume(start, 1));
/// assert!(bucket.try_consume(start + Duration::from_secs(1), 1));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenBucket {
    tokens: f64,
    max_tokens: f64,
    refill_rate_per_sec: FrameRate,
    last_refill: Instant,
}

impl TokenBucket {
    /// Makes a full bucket for `max_tokens` tokens. One for 0 never gives any.
    #[must_use]
    pub fn new(max_tokens: u32, refill_rate_per_sec: FrameRate, now: Instant) -> Self {
        let max_tokens = f64::from(max_tokens);
        Self {
            tokens: max_tokens,
            max_tokens,
            refill_rate_per_sec,
            last_refill: now,
        }
    }

    /// Takes `tokens` tokens. Returns `false` and takes none if there are fewer.
    pub fn try_consume(&mut self, now: Instant, tokens: u32) -> bool {
        if now > self.last_refill {
            let elapsed = now.duration_since(self.last_refill).as_secs_f64();
            let refill = elapsed * self.refill_rate_per_sec.get();
            self.tokens = (self.tokens + refill).min(self.max_tokens);
            self.last_refill = now;
        }
        let cost = f64::from(tokens);
        if self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }

    /// Makes a full bucket for the tokens of one second, but for one at least:
    /// a rate below one per second would otherwise never give any.
    #[must_use]
    pub const fn from_rate(rate_per_sec: FrameRate, now: Instant) -> Self {
        let max_tokens = rate_per_sec.get().max(1.0);
        Self {
            tokens: max_tokens,
            max_tokens,
            refill_rate_per_sec: rate_per_sec,
            last_refill: now,
        }
    }

    /// Tokens after the last call of [`Self::try_consume`], also a part of one.
    #[must_use]
    pub const fn tokens(&self) -> f64 {
        self.tokens
    }

    /// Tokens of a full bucket.
    #[must_use]
    pub const fn max_tokens(&self) -> f64 {
        self.max_tokens
    }

    /// New tokens per second.
    #[must_use]
    pub const fn refill_rate_per_sec(&self) -> FrameRate {
        self.refill_rate_per_sec
    }
}

/// A client of an endpoint.
#[derive(Debug)]
pub(crate) struct ClientHandle {
    pub(crate) session: ServerSessionCore,
    pub(crate) module: Option<Module>,
    pub(crate) last_heard: Instant,
    pub(crate) access: AccessPolicy,
    pub(crate) send_failure_count: u32,
    pub(crate) tx_budget: TokenBucket,
}

impl ClientHandle {
    /// Makes a client that is not linked yet, with the default limit of packets.
    #[must_use]
    pub(crate) fn new(
        protocol: ProtocolKind,
        peer: SocketAddr,
        default_module: Module,
        access: AccessPolicy,
        now: Instant,
    ) -> Self {
        Self {
            session: ServerSessionCore::new(protocol, peer, default_module),
            module: None,
            last_heard: now,
            access,
            send_failure_count: 0,
            tx_budget: TokenBucket::new(
                DEFAULT_TX_BUDGET_MAX_TOKENS,
                DEFAULT_TX_BUDGET_REFILL_PER_SEC,
                now,
            ),
        }
    }

    /// Sets another limit of packets.
    #[must_use]
    pub(crate) const fn with_tx_budget(mut self, budget: TokenBucket) -> Self {
        self.tx_budget = budget;
        self
    }

    /// Address of the station.
    #[must_use]
    #[cfg(test)]
    pub(crate) const fn peer(&self) -> SocketAddr {
        self.session.peer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ONE: FrameRate = match FrameRate::new(1.0) {
        Ok(rate) => rate,
        Err(_) => unreachable!(),
    };

    #[test]
    fn a_bucket_gives_what_it_holds_and_what_the_time_adds() {
        let start = Instant::now();
        let mut bucket = TokenBucket::new(2, ONE, start);
        assert!(bucket.try_consume(start, 2), "it is full at first");
        assert!(!bucket.try_consume(start, 1), "nothing is left");
        let half = start + Duration::from_millis(500);
        assert!(!bucket.try_consume(half, 1), "half a token is none");
        assert!(
            bucket.try_consume(start + Duration::from_secs(1), 1),
            "a second adds one"
        );
        assert!(
            bucket.try_consume(start + Duration::from_secs(100), 2),
            "a full bucket"
        );
        assert!(
            !bucket.try_consume(start + Duration::from_secs(100), 1),
            "a bucket never holds more than when it is full"
        );
    }

    #[test]
    fn a_time_before_the_last_one_adds_nothing() {
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        let mut bucket = TokenBucket::new(1, ONE, start);
        assert!(bucket.try_consume(start, 1), "it is full at first");
        assert!(bucket.try_consume(later, 1), "a second adds one");
        assert!(bucket.try_consume(start, 0), "nothing is always there");
        assert!(
            !bucket.try_consume(later, 1),
            "the same second adds nothing again"
        );
    }

    #[test]
    fn a_low_rate_gives_a_token_now_and_then_and_an_empty_bucket_none()
    -> Result<(), Box<dyn std::error::Error>> {
        let start = Instant::now();
        let mut empty = TokenBucket::new(0, ONE, start);
        assert!(empty.try_consume(start, 0), "nothing is always there");
        assert!(
            !empty.try_consume(start + Duration::from_secs(1), 1),
            "a bucket for no token"
        );
        let mut slow = TokenBucket::from_rate(FrameRate::new(0.05)?, start);
        assert!(slow.try_consume(start, 1), "one token at first");
        assert!(
            !slow.try_consume(start + Duration::from_secs(1), 1),
            "a second is not enough"
        );
        assert!(
            slow.try_consume(start + Duration::from_secs(20), 1),
            "20 seconds are"
        );
        Ok(())
    }
}
