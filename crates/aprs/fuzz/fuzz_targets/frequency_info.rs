#![no_main]
//! Checks that the frequency that any packet announces can be written and read
//! again.

use aprs::AprsData;
use aprs::frequency::FrequencyInfo;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The destination is a part of a Mic-E report.
    let Ok(packet) = AprsData::from_bytes_with_destination(data, "S32U6T") else {
        return;
    };
    let Some(info) = packet.frequency() else {
        return;
    };
    assert_eq!(
        FrequencyInfo::from_text(&info.to_string()),
        Some(info),
        "the written text announces the same"
    );
});
