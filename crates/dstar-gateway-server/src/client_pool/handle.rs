//! A client of an endpoint, and the limit of the packets that it gets.

use std::net::SocketAddr;
use std::time::Instant;

use dstar_gateway_core::ServerSessionCore;
use dstar_gateway_core::types::{Module, ProtocolKind};

use crate::reflector::AccessPolicy;

use super::FrameRate;

/// Limits how many packets go to a client.
///
/// A packet takes a token, and is dropped if there is none. The bucket is full
/// at first and then gets tokens at a [`FrameRate`]. It does not read a clock:
/// the caller gives the time, and one before the last adds nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TokenBucket {
    tokens: f64,
    rate: FrameRate,
    last_refill: Instant,
}

impl TokenBucket {
    /// Makes a full bucket.
    pub(crate) const fn new(rate: FrameRate, now: Instant) -> Self {
        Self {
            tokens: Self::size(rate),
            rate,
            last_refill: now,
        }
    }

    /// Tokens of a full bucket: those of a second, but one at least. A rate below
    /// one per second would otherwise never give any.
    const fn size(rate: FrameRate) -> f64 {
        rate.get().max(1.0)
    }

    /// Takes a token. Returns `false` if there is none.
    pub(crate) fn try_consume(&mut self, now: Instant) -> bool {
        if now > self.last_refill {
            let elapsed = now.duration_since(self.last_refill).as_secs_f64();
            let new = elapsed * self.rate.get();
            self.tokens = (self.tokens + new).min(Self::size(self.rate));
            self.last_refill = now;
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

/// A client of an endpoint.
#[derive(Debug)]
pub(crate) struct ClientHandle {
    pub(crate) session: ServerSessionCore,
    pub(crate) last_heard: Instant,
    pub(crate) access: AccessPolicy,
    pub(crate) send_failure_count: u32,
    pub(crate) tx_budget: TokenBucket,
}

impl ClientHandle {
    /// Makes a client that is not linked yet. It gets at most `rate` voice
    /// packets.
    #[must_use]
    pub(crate) const fn new(
        protocol: ProtocolKind,
        peer: SocketAddr,
        default_module: Module,
        access: AccessPolicy,
        rate: FrameRate,
        now: Instant,
    ) -> Self {
        Self {
            session: ServerSessionCore::new(protocol, peer, default_module),
            last_heard: now,
            access,
            send_failure_count: 0,
            tx_budget: TokenBucket::new(rate, now),
        }
    }

    /// Module of the reflector that the client is linked to.
    #[must_use]
    pub(crate) fn module(&self) -> Option<Module> {
        self.session.reflector_module()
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

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_bucket_gives_what_it_holds_and_what_the_time_adds() -> TestResult {
        let start = Instant::now();
        let mut bucket = TokenBucket::new(FrameRate::new(2.0)?, start);
        for (milliseconds, given) in [
            // It is full at first.
            (0, 2),
            // Half a token is none.
            (250, 0),
            (500, 1),
            (1500, 2),
            // It never holds more than when it is full.
            (100_000, 2),
        ] {
            let now = start + Duration::from_millis(milliseconds);
            let taken = (0..10).filter(|_| bucket.try_consume(now)).count();
            assert_eq!(taken, given, "after {milliseconds} ms");
        }
        Ok(())
    }

    #[test]
    fn a_time_before_the_last_one_adds_nothing() -> TestResult {
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        let mut bucket = TokenBucket::new(FrameRate::new(1.0)?, start);
        for (now, given) in [(start, true), (later, true), (start, false), (later, false)] {
            assert_eq!(bucket.try_consume(now), given, "{:?}", now - start);
        }
        Ok(())
    }

    #[test]
    fn a_low_rate_gives_a_token_now_and_then() -> TestResult {
        let start = Instant::now();
        let mut slow = TokenBucket::new(FrameRate::new(0.05)?, start);
        for (seconds, given) in [(0, true), (1, false), (19, false), (20, true)] {
            let now = start + Duration::from_secs(seconds);
            assert_eq!(slow.try_consume(now), given, "after {seconds} s");
        }
        Ok(())
    }
}
