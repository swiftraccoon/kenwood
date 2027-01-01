#![no_main]
//! Checks exact preservation of channel flags, programmed records and unused
//! slot data.

use kenwood_thd75::types::{StoredChannel, StoredChannelData, StoredChannelFlag};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((flag, body)) = data.split_first_chunk::<{ StoredChannelFlag::WIRE_SIZE }>() else {
        return;
    };
    let mut record = [0_u8; StoredChannel::BYTE_SIZE];
    for (out, &input) in record.iter_mut().zip(body) {
        *out = input;
    }
    let channel = StoredChannel::from_bytes(&record);
    if let Ok(decoded) = &channel {
        assert_eq!(decoded.to_bytes(), record, "stored fields must be lossless");
    }
    if let Ok(decoded) = StoredChannelFlag::try_from_wire(*flag) {
        assert_eq!(
            decoded.to_wire_bytes(),
            *flag,
            "opaque flag bits must survive"
        );
        let slot = StoredChannelData::from_bytes(&record, decoded);
        let valid =
            decoded.is_empty() || channel.is_ok_and(|value| value.validate_programmed().is_ok());
        assert_eq!(slot.is_ok(), valid, "the flag determines the slot's domain");
        if let Ok(value) = slot {
            assert_eq!(value.to_bytes(), record, "slot bytes must survive decoding");
        }
    }
});
