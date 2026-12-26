//! Numbers for the voice streams that a program sends.

use std::time::{SystemTime, UNIX_EPOCH};

use dstar_gateway_core::types::StreamId;

/// A number for a new voice stream, made from the time of day.
///
/// Receivers tell by the number that another stream begins. Two calls within
/// the resolution of the clock return the same one.
#[must_use]
pub fn fresh_stream_id() -> StreamId {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the low 16 bits, which change fastest, are the seed"
    )]
    let seed = (elapsed.subsec_nanos() ^ elapsed.as_secs() as u32) as u16;
    StreamId::from_seed(seed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn fresh_stream_ids_vary_across_draws() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100 {
            let _newly_seen = seen.insert(super::fresh_stream_id().get());
        }
        assert!(
            seen.len() > 1,
            "100 clock-seeded draws must not all collide"
        );
    }
}
