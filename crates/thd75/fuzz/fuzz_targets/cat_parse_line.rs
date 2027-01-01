#![no_main]
//! Checks that CAT notifications retain their band, value and order across read
//! boundaries.

use kenwood_thd75::protocol::{Codec, Response, parse};
use kenwood_thd75::types::{Band, SMeterReading};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&chunk, values)) = data.split_first() else {
        return;
    };
    // Each byte generates one notification. CRLF and CR can share the stream.
    let mut wire = Vec::new();
    for &value in values {
        let band = b'0' + value % Band::COUNT;
        if value & 2 == 0 {
            wire.extend_from_slice(&[b'B', b'Y', b' ', band, b',', b'0' + (value >> 7)]);
        } else {
            let level = b'0' + (value >> 2) % SMeterReading::COUNT;
            wire.extend_from_slice(&[b'S', b'M', b' ', band, b',', level]);
        }
        wire.push(b'\r');
        if value & 4 != 0 {
            wire.push(b'\n');
        }
    }

    let mut codec = Codec::new();
    let mut expected = values.iter().copied();
    for part in wire.chunks(usize::from(chunk) + 1) {
        assert!(codec.feed(part).is_ok(), "bounded CAT chunk must fit");
        while let Some(frame) = codec.next_frame() {
            let actual = parse(&frame);
            let value = expected.next();
            assert!(
                value.is_some_and(|byte| match &actual {
                    Ok(Response::Busy { band, busy }) => {
                        byte & 2 == 0
                            && u8::from(*band) == byte % Band::COUNT
                            && *busy == (byte >= 128)
                    }
                    Ok(Response::Smeter { band, level }) => {
                        byte & 2 != 0
                            && u8::from(*band) == byte % Band::COUNT
                            && level.as_raw() == (byte >> 2) % SMeterReading::COUNT
                    }
                    _ => false,
                }),
                "notification {value:?} decoded as {actual:?}"
            );
        }
    }
    assert_eq!(expected.len(), 0, "every notification must be delivered");
    assert!(codec.is_empty(), "a trailing LF must be consumed");
});
