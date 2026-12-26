#![no_main]
//! Checks that a sentence keeps its text and that the cut of a stream does not
//! matter.

use libfuzzer_sys::fuzz_target;
use nmea_codec::{RawSentence, Sentence, SentenceReader, read_log, read_track};

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = RawSentence::parse(data) {
        assert_eq!(raw.as_str().as_bytes(), data, "a sentence keeps its text");
        assert_eq!(
            RawSentence::new(raw.body()).map(|made| made.body() == raw.body()),
            Ok(true),
            "the text of a sentence makes the same sentence"
        );
    }
    if let Ok(sentence) = Sentence::parse(data) {
        assert_eq!(
            sentence.as_str().as_bytes(),
            data,
            "a sentence keeps its text"
        );
    }
    let (front, back) = data.split_at(data.len() / 2);
    let mut cut = SentenceReader::new();
    let mut sentences = cut.push(front);
    sentences.extend(cut.push(back));
    let mut whole = SentenceReader::new();
    assert_eq!(sentences, whole.push(data), "the cut of a stream matters");
    assert_eq!(cut.finish(), whole.finish(), "the cut of a stream matters");
    assert!(
        read_track(data).len() <= read_log(data).count(),
        "a line gives more than one fix"
    );
});
