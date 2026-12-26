#![no_main]
//! Checks that a voice recording has no more samples than its file.

use kenwood_card::recording::Recording;
use libfuzzer_sys::fuzz_target;

fn check(file: &[u8]) {
    if let Ok(recording) = Recording::parse(file) {
        let samples = recording.samples();
        assert!(
            2 * samples.len() < file.len(),
            "the header takes a part too"
        );
        assert_eq!(samples.count(), recording.samples().len(), "each is read");
        let _duration = recording.duration();
    }
}

fuzz_target!(|data: &[u8]| {
    check(data);

    // The same parts in a file that says its right length.
    let length = u32::try_from(data.len() + 4).unwrap_or(u32::MAX);
    check(&[b"RIFF", &length.to_le_bytes()[..], b"WAVE", data].concat());
});
