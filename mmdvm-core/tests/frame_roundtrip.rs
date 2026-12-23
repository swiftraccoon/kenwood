//! Framing vectors and incremental decoding properties.

use checked_newtype as _;
use thiserror as _;

use mmdvm_core::{
    Command, FrameReader, MAX_PAYLOAD_LEN, MMDVM_FRAME_START, MmdvmError, MmdvmFrame,
};
use proptest::prelude::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn short_and_extended_wire_vectors_have_independent_expected_headers() -> TestResult {
    assert_eq!(
        MmdvmFrame::new(Command::GET_VERSION).to_bytes(),
        [0xE0, 3, 0]
    );
    let frame = MmdvmFrame::with_payload(Command::DSTAR_DATA, vec![0xAA; 12])?;
    let wire = frame.to_bytes();
    assert_eq!(wire.get(..3), Some([0xE0, 15, 0x11].as_slice()));
    assert_eq!(wire.get(3..), Some([0xAA; 12].as_slice()));

    let frame = MmdvmFrame::with_payload(Command::FM_DATA, vec![0x55; 300])?;
    let wire = frame.to_bytes();
    assert_eq!(wire.get(..4), Some([0xE0, 0, 49, 0x65].as_slice()));
    assert_eq!(wire.len(), 304);
    let (decoded, consumed) = MmdvmFrame::from_bytes(&wire)?.ok_or("missing complete frame")?;
    assert_eq!(decoded, frame);
    assert_eq!(consumed, 304);
    Ok(())
}

#[test]
fn complete_frames_leave_subsequent_bytes_with_the_caller() -> TestResult {
    let wire = [MMDVM_FRAME_START, 3, 0, 0xAA, 0xBB];
    let (frame, consumed) = MmdvmFrame::from_bytes(&wire)?.ok_or("missing complete frame")?;
    assert_eq!(frame.command(), Command::GET_VERSION);
    assert_eq!(frame.payload(), []);
    assert_eq!(consumed, 3);
    assert_eq!(wire.get(consumed..), Some([0xAA, 0xBB].as_slice()));
    Ok(())
}

#[test]
fn malformed_start_and_short_lengths_are_rejected() -> TestResult {
    let _valid = MmdvmFrame::from_bytes(&[MMDVM_FRAME_START, 3, 0])?;
    let invalid = MmdvmFrame::from_bytes(&[0xFF, 3, 0]);
    assert!(
        matches!(invalid, Err(MmdvmError::InvalidStartByte { got: 0xFF })),
        "{invalid:?}"
    );
    for length in [1, 2] {
        let invalid = MmdvmFrame::from_bytes(&[MMDVM_FRAME_START, length]);
        assert!(
            matches!(invalid, Err(MmdvmError::InvalidLength { len }) if len == length),
            "{invalid:?}"
        );
    }
    Ok(())
}

/// All frames that the reader has now, and how many errors came between them.
fn drain(reader: &mut FrameReader) -> (Vec<MmdvmFrame>, usize) {
    let results: Vec<_> = std::iter::from_fn(|| reader.next_frame()).collect();
    let all = results.len();
    let frames: Vec<_> = results.into_iter().filter_map(Result::ok).collect();
    let errors = all - frames.len();
    (frames, errors)
}

#[test]
fn a_start_byte_with_an_impossible_length_costs_no_frame() {
    // A frame has at least 3 bytes, so the length 2 begins none. The byte behind
    // it begins a real frame.
    let mut reader = FrameReader::new();
    reader.push(&[0x13, 0x37, 0xE0, 2, 0xE0, 3, 0x13]);
    let (frames, errors) = drain(&mut reader);
    assert_eq!(
        frames,
        [MmdvmFrame::new(Command::DSTAR_EOT)],
        "the frame behind the damage"
    );
    assert_eq!(errors, 2, "once for the noise, once for the length");
}

#[test]
fn the_rest_of_a_frame_can_come_later() {
    let mut reader = FrameReader::new();
    for byte in [0xE0, 4, 0x70] {
        reader.push(&[byte]);
        assert!(reader.next_frame().is_none(), "no frame after {byte:#04x}");
    }
    reader.push(&[0x02, 0xE0]);
    let (frames, errors) = drain(&mut reader);
    assert_eq!((frames.len(), errors), (1, 0), "{frames:?}");
}

proptest! {
    /// However the stream is cut, each frame comes out whole and in order, and
    /// noise in front of it does not cost it.
    #[test]
    fn prop_reader_finds_every_frame(
        parts in proptest::collection::vec(
            (
                proptest::collection::vec(0_u8..MMDVM_FRAME_START, 0..4),
                any::<u8>(),
                proptest::collection::vec(any::<u8>(), 0..=MAX_PAYLOAD_LEN),
            ),
            0..6,
        ),
        size in 1_usize..700,
    ) {
        let mut stream = Vec::new();
        let mut sent = Vec::new();
        for (noise, command, payload) in parts {
            let frame = MmdvmFrame::with_payload(Command::from(command), payload)
                .map_err(to_test_error)?;
            stream.extend(noise);
            stream.extend(frame.to_bytes());
            sent.push(frame);
        }
        let mut reader = FrameReader::new();
        let mut found = Vec::new();
        for piece in stream.chunks(size) {
            reader.push(piece);
            found.extend(drain(&mut reader).0);
        }
        prop_assert_eq!(found, sent);
        prop_assert_eq!(reader, FrameReader::new(), "nothing is left");
    }

    /// A frame that is written and read again is the same.
    #[test]
    fn prop_roundtrip_any_command_payload(
        command in any::<u8>(),
        payload in proptest::collection::vec(any::<u8>(), 0..=MAX_PAYLOAD_LEN),
    ) {
        let frame = MmdvmFrame::with_payload(Command::from(command), payload)
            .map_err(to_test_error)?;
        let wire = frame.to_bytes();
        let (parsed, consumed) = MmdvmFrame::from_bytes(&wire)
            .map_err(to_test_error)?
            .ok_or_else(|| TestCaseError::fail("expected full frame"))?;
        prop_assert_eq!(consumed, wire.len());
        prop_assert_eq!(parsed, frame);
    }

    /// Any bytes give an error, `None`, or a frame that lies within them and has
    /// at most 506 bytes of payload.
    #[test]
    fn prop_decode_arbitrary_bytes_never_panics(
        data in proptest::collection::vec(any::<u8>(), 0..600),
    ) {
        if let Ok(Some((frame, consumed))) = MmdvmFrame::from_bytes(&data) {
            prop_assert!(consumed <= data.len());
            prop_assert!(frame.payload().len() <= MAX_PAYLOAD_LEN);
        }
    }

    /// A part of a frame gives `None`, in both forms.
    #[test]
    fn prop_partial_frames_request_more_bytes(
        command in any::<u8>(),
        payload in proptest::collection::vec(any::<u8>(), 0..=MAX_PAYLOAD_LEN),
    ) {
        let frame = MmdvmFrame::with_payload(Command::from(command), payload)
            .map_err(to_test_error)?;
        let wire = frame.to_bytes();
        for length in 0..wire.len() {
            let prefix = wire.get(..length).ok_or_else(|| TestCaseError::fail("prefix in bounds"))?;
            let result = MmdvmFrame::from_bytes(prefix);
            prop_assert!(matches!(result, Ok(None)), "prefix {length}: {result:?}");
        }
    }
}

fn to_test_error<E: std::fmt::Debug>(error: E) -> TestCaseError {
    TestCaseError::fail(format!("{error:?}"))
}
