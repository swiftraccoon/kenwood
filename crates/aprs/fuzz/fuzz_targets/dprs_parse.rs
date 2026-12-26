#![no_main]
//! Checks that a D-PRS sentence that was read can be written and read again.

use aprs::dprs::{ChecksumPolicy, DprsPacket};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(packet) = DprsPacket::parse(text, ChecksumPolicy::Ignore) else {
        return;
    };
    let _data = packet.data();
    assert_eq!(
        packet.to_sentence().parse(),
        Ok(packet),
        "the written sentence has a right checksum and gives the packet"
    );
});
