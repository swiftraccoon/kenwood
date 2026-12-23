//! Read the slow data of a stream whose frames arrive in any order.
#![no_main]

use dstar_gateway_core::{
    FrameSequence, GpsLine, SlowData, SlowDataCollector, SlowDataError, descramble, scramble,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut collector = SlowDataCollector::new();
    let mut due = FrameSequence::ZERO;
    for &[step, bytes @ ..] in data.as_chunks::<4>().0 {
        assert_eq!(
            descramble(scramble(bytes)),
            bytes,
            "scrambling is reversible"
        );
        // Most frames come in order, some bytes name another number.
        let sequence = FrameSequence::new(step).unwrap_or(due);
        due = sequence.next();

        for item in collector.push(sequence, scramble(bytes)) {
            match item {
                Ok(SlowData::Gps(line)) => {
                    assert_eq!(
                        line.as_str().parse::<GpsLine>().as_ref(),
                        Ok(&line),
                        "a received line is a valid one"
                    );
                }
                Err(SlowDataError::GpsGap { missing }) => {
                    assert!((1..=17).contains(&missing), "{missing} missing frames");
                }
                Ok(_) | Err(_) => {}
            }
        }
    }
});
