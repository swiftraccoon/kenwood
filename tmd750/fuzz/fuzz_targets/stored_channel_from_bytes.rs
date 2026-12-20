#![no_main]
//! Checks byte-preserving decoding of stored channels and their flags.

use kenwood_tmd750::types::{StoredChannel, StoredChannelFlag};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some(bytes) = data.first_chunk()
        && let Ok(channel) = StoredChannel::from_bytes(bytes)
    {
        assert_eq!(
            channel.to_bytes(),
            *bytes,
            "a decoded record re-encodes exactly"
        );
    }
    if let Some(bytes) = data.first_chunk()
        && let Ok(flag) = StoredChannelFlag::from_bytes(*bytes)
    {
        assert_eq!(flag.to_bytes(), *bytes, "a decoded flag re-encodes exactly");
    }
});
