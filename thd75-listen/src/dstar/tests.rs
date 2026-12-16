//! Scripted receive-only modem sessions and speech boundaries.

use super::*;
use dstar_gateway_core::{HeaderFlags, Suffix, VoiceFrame};
use kenwood_transport::MockTransport;

#[test]
fn spoken_status_and_callsigns_are_separate_from_audio() -> Result<(), Failure> {
    let source = header().my_call;
    let destination = Callsign::from_wire_bytes(*b"CQCQCQ  ");
    let line = announcement(source, destination);
    assert_eq!(line, "Receiving W1AW for CQCQCQ.");
    thd75_repl::lint::check_output(&line)?;
    thd75_repl::lint::check_output(LISTENING)?;
    thd75_repl::lint::check_output(TERMINAL_ACTIVE)?;
    thd75_repl::lint::check_output(&Receiver::default().summary())?;
    let malformed = Callsign::from_wire_bytes(*b"A\r\n\x1b[2J ");
    let line = announcement(malformed, malformed);
    assert_eq!(line, "Receiving unknown for unknown.");
    thd75_repl::lint::check_output(&line)?;
    Ok(())
}

pub(super) fn header() -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
        ur_call: Callsign::from_wire_bytes(*b"       E"),
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::EMPTY,
    }
}

pub(super) fn voice() -> VoiceFrame {
    VoiceFrame {
        // REF030 speech frame from the mbelib-rs synthesis tuning fixtures.
        ambe: [0xf8, 0x98, 0x96, 0x1a, 0x62, 0x7b, 0xc0, 0x3c, 0x90],
        ..VoiceFrame::silence()
    }
}

#[test]
fn source_options_are_disjoint_and_checked_before_io() -> Result<(), Failure> {
    let parse =
        |args: &[&str]| Source::parse(&args.iter().copied().map(String::from).collect::<Vec<_>>());
    assert!(
        matches!(parse(&["--dstar-bt", "paired", "1"])?, Source::Bluetooth { peer, duration } if peer == "paired" && duration == Duration::from_secs(1)),
        "Bluetooth peer or duration changed"
    );
    assert!(
        matches!(parse(&["--dstar-file", "voice.bin"])?, Source::Recording(path) if path == std::path::Path::new("voice.bin")),
        "recording path changed"
    );
    let flag = "--dstar-ref";
    let peer = "ref.example:20001";
    assert!(
        matches!(
            parse(&[flag, peer, "W1AW", "C", "65535"])?,
            Source::Reflector(_)
        ),
        "valid reflector request refused"
    );
    for invalid in [
        &[flag, peer, "W1AW", "C", "0"][..],
        &[flag, peer, "W1AW", "C", "65536"],
        &[flag, peer, "W1AW", "c", "5"],
        &[flag, peer, "W1AW", "AB", "5"],
        &[flag, peer, "", "C", "5"],
        &[flag, peer, "ABCDEFGH", "C", "5"],
        &[flag, peer, "W1AW", "C"],
        &[flag, peer, "W1AW", "C", "5", "extra"],
        &["--dstar-file", "   "],
        &["--dstar-file", "voice.bin", "60"],
        &["--dstar-bt", "paired", "0"],
        &["--dstar-bt", "", "30"],
        &["--dstar-bt", "paired", "10", "extra"],
    ] {
        assert!(parse(invalid).is_err(), "accepted {invalid:?}");
    }
    Ok(())
}

#[test]
fn recording_decodes_exact_mono_samples_and_rejects_damaged_input() -> Result<(), Failure> {
    let mut bytes = header().encode().to_vec();
    assert!(
        playback(bytes.as_slice(), std::io::sink()).is_err(),
        "empty recording"
    );
    let mut expected = Vec::new();
    let mut decoder = AmbeDecoder::new();
    for _ in 0..4 {
        bytes.extend_from_slice(&voice().ambe);
        expected.extend(
            decoder
                .decode_frame(&voice().ambe)
                .into_iter()
                .flat_map(i16::to_le_bytes),
        );
    }
    let mut actual = Vec::new();
    let report = playback(bytes.as_slice(), &mut actual)?;
    assert!(
        actual.iter().any(|&value| value != 0),
        "recording decoded to silence"
    );
    assert_eq!(expected, actual);
    assert_eq!((report.calls, report.frames, report.losses), (1, 4, 0));
    let mut corrupt = bytes.clone();
    *corrupt.first_mut().ok_or("empty header")? ^= 1;
    actual.clear();
    assert!(
        playback(corrupt.as_slice(), &mut actual).is_err(),
        "bad CRC"
    );
    assert!(actual.is_empty(), "bad CRC reached the speaker");
    let _last_byte = bytes.pop().ok_or("missing speech data")?;
    assert!(
        playback(bytes.as_slice(), std::io::sink()).is_err(),
        "short final frame"
    );
    assert!(
        playback(&[0_u8; 40][..], std::io::sink()).is_err(),
        "short header"
    );
    Ok(())
}

#[test]
fn only_an_open_call_produces_audio_and_gaps_reset_prediction() -> Result<(), Failure> {
    let mut receiver = Receiver::default();
    let data = DstarEvent::VoiceData(voice());
    let start = DstarEvent::VoiceStart(header());
    assert!(
        receiver.consume(&data).is_none(),
        "orphan data produced sound"
    );
    for boundary in [
        DstarEvent::VoiceLost,
        DstarEvent::EventsDropped { count: 3 },
        DstarEvent::VoiceEnd,
    ] {
        assert!(receiver.consume(&start).is_none(), "header produced sound");
        let mut reference = AmbeDecoder::new();
        for _ in 0..4 {
            let expected: Vec<_> = reference
                .decode_frame(&voice().ambe)
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect();
            let frame = receiver.consume(&data).ok_or("missing voice frame")?;
            assert_eq!(frame.as_slice(), expected);
        }
        assert!(
            receiver.consume(&boundary).is_none(),
            "boundary produced sound"
        );
        assert!(
            receiver.consume(&data).is_none(),
            "data after boundary produced sound"
        );
    }
    assert_eq!(
        (receiver.calls, receiver.frames, receiver.losses),
        (3, 12, 4)
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn modem_stream_routes_voice_without_echoing_an_echo_request() -> Result<(), Failure> {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"ID\r", &[]);
    for _ in 0..2 {
        mock.expect(b"\xe0\x03\x00", b"\xe0\x12\x00\x01TH-D75 RTM1.00");
    }
    mock.expect(b"\xe0\x03\x01", &[]);
    mock.expect(
        b"\xe0\x0a\x02\x00\x01\x00\x00\x80\x80\x00",
        b"\xe0\x04\x70\x02",
    );
    mock.expect(b"\xe0\x04\x03\x01", b"\xe0\x04\x70\x03");
    let status = b"\xe0\x0a\x01\x01\x01\x00\x7f\x00\x00\x00";
    mock.expect(b"\xe0\x03\x01", status);
    let mut incoming = vec![0xe0, 44, 0x10];
    incoming.extend_from_slice(&header().encode());
    incoming.extend_from_slice(&[0xe0, 15, 0x11]);
    incoming.extend_from_slice(&voice().ambe);
    incoming.extend_from_slice(&voice().slow_data);
    incoming.extend_from_slice(&[0xe0, 3, 0x13]);
    incoming.extend_from_slice(status);
    mock.expect(b"\xe0\x03\x01", incoming);
    mock.expect(b"\xe0\x03\x01", status);
    let mut audio = Vec::new();
    let report = Box::pin(receive(
        EitherTransport::Mock(mock),
        Duration::from_millis(100),
        |frame| {
            audio.extend_from_slice(&frame);
            Ok(())
        },
    ))
    .await?;
    assert_eq!((report.calls, report.frames, report.losses), (1, 1, 0));
    assert_eq!(audio.len(), 320);
    Ok(())
}
