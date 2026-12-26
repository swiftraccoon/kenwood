#![no_main]
//! Checks position-record wire preservation, also when the decoded fields are
//! stored again, and decoded geographic bounds.

use kenwood_tmd750::memory::position::{POSITION_RECORD_SIZE, StoredPosition};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(bytes) = <[u8; POSITION_RECORD_SIZE]>::try_from(data)
        && let Ok(mut position) = StoredPosition::from_bytes(bytes)
    {
        assert_eq!(
            position.to_bytes(),
            bytes,
            "a decoded record keeps every byte"
        );
        if let Some(place) = position.place() {
            assert!(
                place.latitude.degrees().abs() <= 90.0,
                "a decoded latitude lies within 90 degrees"
            );
            assert!(
                place.longitude.degrees().abs() <= 180.0,
                "a decoded longitude lies within 180 degrees"
            );
            position.set_place(place);
        }
        position.set_name(position.name());
        position.set_time_utc(position.time_utc());
        if let Some(symbol) = position.symbol() {
            position.set_symbol(symbol);
        }
        assert_eq!(
            position.to_bytes(),
            bytes,
            "a decoded field is stored as it was"
        );
    }
});
