//! The bytes of every packet, written out by hand.
//!
//! The vectors follow the layouts that the `codec` modules describe. The
//! checksum in the header vector was computed with another program.

use checked_newtype as _;
use proptest as _;
use thiserror as _;
use tracing as _;
use trybuild as _;

use dstar_gateway_core::codec::{
    DecodeError, Link2Result, Packet, Poll, StreamEncoder, VoicePacket, dcs, dextra, dplus,
    encode_link_ack, encode_link_nak,
};
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DcsReflector, Diagnostic, DstarHeader, FrameSequence, HeaderFlags,
    Module, NullSink, ProtocolKind, RepeaterIdentity, RoutingCallsign, StreamId, Suffix,
    VoiceFrame,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const STREAM: StreamId = StreamId::new(0x1234).unwrap();
const FIVE: FrameSequence = FrameSequence::new(5).unwrap();

const HEADER: DstarHeader = DstarHeader {
    flags: HeaderFlags::NONE,
    rpt2: Callsign::from_wire_bytes(*b"XRF030 C"),
    rpt1: Callsign::from_wire_bytes(*b"W1AW   B"),
    ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
    my_call: Callsign::from_wire_bytes(*b"W1AW    "),
    my_suffix: Suffix::from_wire_bytes(*b"TEST"),
};
const HEADER_FIELDS: &[u8] = b"\0\0\0XRF030 CW1AW   BCQCQCQ  W1AW    TEST";

const VOICE: VoiceFrame = VoiceFrame {
    ambe: *b"AMBEVOICE",
    slow_data: *b"abc",
};

/// A packet, what the crate writes for it, and what it has to be.
struct Case {
    name: &'static str,
    protocol: ProtocolKind,
    packet: Packet,
    encoded: Vec<u8>,
    bytes: Vec<u8>,
}

fn station() -> Result<RepeaterIdentity, dstar_gateway_core::TypeError> {
    Ok(RepeaterIdentity {
        callsign: "W1AW".parse()?,
        module: Module::B,
    })
}

const fn stream(protocol: ProtocolKind) -> StreamEncoder {
    StreamEncoder {
        protocol,
        stream_id: STREAM,
        header: HEADER,
    }
}

/// `bytes` with zeros up to `length`.
fn filled(length: usize, bytes: &[u8]) -> Vec<u8> {
    let mut packet = bytes.to_vec();
    packet.resize(length, 0);
    packet
}

fn dplus_control() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    let protocol = ProtocolKind::DPlus;
    let callsign: RoutingCallsign = "W1AW".parse()?;
    let mut cases = vec![
        Case {
            name: "first link request",
            protocol,
            packet: Packet::Link1,
            encoded: dplus::LINK1.to_vec(),
            bytes: b"\x05\0\x18\0\x01".to_vec(),
        },
        Case {
            name: "second link request",
            protocol,
            packet: Packet::Link2 {
                callsign: callsign.into(),
            },
            encoded: dplus::encode_link2(callsign).to_vec(),
            bytes: b"\x1C\xC0\x04\0W1AW\0\0\0\0\0\0\0\0\0\0\0\0DV019999".to_vec(),
        },
        Case {
            name: "end of the link",
            protocol,
            packet: Packet::Unlink { station: None },
            encoded: dplus::UNLINK.to_vec(),
            bytes: b"\x05\0\x18\0\0".to_vec(),
        },
        Case {
            name: "poll",
            protocol,
            packet: Packet::Poll(Poll::DPlus),
            encoded: Poll::DPlus.encode(),
            bytes: b"\x03\x60\0".to_vec(),
        },
    ];
    for (result, bytes) in [
        (Link2Result::Accept, b"\x08\xC0\x04\0OKRW"),
        (Link2Result::Busy, b"\x08\xC0\x04\0BUSY"),
        (
            Link2Result::Unknown { reply: *b"FAIL" },
            b"\x08\xC0\x04\0FAIL",
        ),
    ] {
        cases.push(Case {
            name: "answer to the second link request",
            protocol,
            packet: Packet::Link2Reply { result },
            encoded: dplus::encode_link2_reply(result).to_vec(),
            bytes: bytes.to_vec(),
        });
    }
    Ok(cases)
}

fn dextra_control() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    let protocol = ProtocolKind::DExtra;
    let station = station()?;
    let callsign = station.callsign.into();
    Ok(vec![
        Case {
            name: "link request",
            protocol,
            packet: Packet::Link {
                station,
                reflector_module: Module::C,
                wants_unlinked: true,
            },
            encoded: dextra::encode_link(station, Module::C).to_vec(),
            bytes: b"W1AW    BC\x0B".to_vec(),
        },
        Case {
            name: "end of the link",
            protocol,
            packet: Packet::Unlink {
                station: Some(station),
            },
            encoded: dextra::encode_unlink(station).to_vec(),
            bytes: b"W1AW    B \0".to_vec(),
        },
        Case {
            name: "confirmed end of the link",
            protocol,
            packet: Packet::Unlinked,
            encoded: dextra::UNLINKED.to_vec(),
            bytes: b"DISCONNECTED".to_vec(),
        },
        Case {
            name: "poll",
            protocol,
            packet: Packet::Poll(Poll::DExtra { callsign }),
            encoded: Poll::DExtra { callsign }.encode(),
            bytes: b"W1AW    \0".to_vec(),
        },
    ])
}

fn dcs_control() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    let protocol = ProtocolKind::Dcs;
    let station = station()?;
    let target: DcsReflector = "DCS030".parse()?;
    let poll = Poll::Dcs {
        callsign: station.callsign.into(),
        reflector: target.into(),
    };
    let reflector = RepeaterIdentity {
        callsign: target.into(),
        module: Module::C,
    };
    let mut cases = vec![
        Case {
            name: "end of the link",
            protocol,
            packet: Packet::Unlink {
                station: Some(station),
            },
            encoded: dcs::encode_unlink(station, target).to_vec(),
            bytes: b"W1AW    B \0DCS030  ".to_vec(),
        },
        Case {
            name: "poll",
            protocol,
            packet: Packet::Poll(poll),
            encoded: poll.encode(),
            bytes: b"W1AW    \0DCS030  ".to_vec(),
        },
        Case {
            name: "keepalive of the reflector",
            protocol,
            packet: Packet::Poll(Poll::Dcs {
                callsign: station.into(),
                reflector: reflector.into(),
            }),
            encoded: dcs::encode_keepalive(reflector, station).to_vec(),
            bytes: b"DCS030 C W1AW   BB\x0A\0  ".to_vec(),
        },
    ];
    for (gateway, name) in [
        (dcs::GatewayType::Repeater, "REPEATER"),
        (dcs::GatewayType::Hotspot, "HOTSPOT"),
        (dcs::GatewayType::Dongle, "DONGLE"),
        (dcs::GatewayType::StarNet, "STARNET"),
    ] {
        let start = format!(
            "W1AW    BC\0DCS030  <table border=\"0\" width=\"95%\"><tr><td>{name}</td></tr></table>"
        );
        cases.push(Case {
            name: "link request",
            protocol,
            packet: Packet::Link {
                station,
                reflector_module: Module::C,
                wants_unlinked: false,
            },
            encoded: dcs::encode_link(station, Module::C, target, gateway).to_vec(),
            bytes: filled(519, start.as_bytes()),
        });
    }
    Ok(cases)
}

/// The answers to a link request are the same in `DExtra` and `DCS`.
fn link_answers() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    let station = station()?;
    let mut cases = Vec::new();
    for protocol in [ProtocolKind::DExtra, ProtocolKind::Dcs] {
        cases.push(Case {
            name: "link accepted",
            protocol,
            packet: Packet::LinkAck {
                station,
                reflector_module: Module::C,
            },
            encoded: encode_link_ack(station, Module::C).to_vec(),
            bytes: b"W1AW    BCACK\0".to_vec(),
        });
        for (reflector_module, bytes) in [
            (Some(Module::C), b"W1AW    BCNAK\0"),
            (None, b"W1AW    B NAK\0"),
        ] {
            cases.push(Case {
                name: "link refused or ended",
                protocol,
                packet: Packet::LinkNak {
                    station,
                    reflector_module,
                },
                encoded: encode_link_nak(station, reflector_module).to_vec(),
                bytes: bytes.to_vec(),
            });
        }
    }
    Ok(cases)
}

fn dsvt_header() -> Vec<u8> {
    let start = b"DSVT\x10\0\0\0\x20\0\x01\x02\x34\x12\x80";
    [start, HEADER_FIELDS, b"\xEF\x18"].concat()
}

fn dsvt_frame(number: u8, voice: &[u8; 9], slow_data: [u8; 3]) -> Vec<u8> {
    let start = b"DSVT\x20\0\0\0\x20\0\x01\x02\x34\x12";
    [start, [number].as_slice(), voice, &slow_data].concat()
}

fn dcs_voice(number: u8, voice: &[u8; 9], slow_data: [u8; 3]) -> Vec<u8> {
    let bytes = [
        b"0001",
        HEADER_FIELDS,
        b"\x34\x12",
        &[number],
        voice,
        &slow_data,
        b"\0\0\0\x01\0\x21",
    ]
    .concat();
    filled(100, &bytes)
}

/// Header, a frame with the number 5, and the end with the same number.
fn voice() -> Vec<Case> {
    let header = VoicePacket::Header {
        stream_id: STREAM,
        header: HEADER,
    };
    let frame = |header| VoicePacket::Frame {
        stream_id: STREAM,
        header,
        seq: 5,
        frame: VOICE,
    };
    let end = VoicePacket::End {
        stream_id: STREAM,
        seq: 0x45,
    };
    let [dplus, dextra, dcs] = ProtocolKind::ALL.map(stream);
    let voice = dsvt_frame(5, &VOICE.ambe, VOICE.slow_data);
    let dplus_end = dsvt_frame(0x45, &AMBE_SILENCE, [0x55; 3]);
    [
        (
            "header",
            dplus,
            header,
            dplus.encode_header(),
            [b"\x3A\x80", dsvt_header().as_slice()].concat(),
        ),
        (
            "frame",
            dplus,
            frame(None),
            Some(dplus.encode_frame(FIVE, &VOICE)),
            [b"\x1D\x80", voice.as_slice()].concat(),
        ),
        (
            "end",
            dplus,
            end,
            Some(dplus.encode_end(FIVE)),
            [b"\x20\x80", dplus_end.as_slice(), b"\x55\xC8\x7A"].concat(),
        ),
        (
            "header",
            dextra,
            header,
            dextra.encode_header(),
            dsvt_header(),
        ),
        (
            "frame",
            dextra,
            frame(None),
            Some(dextra.encode_frame(FIVE, &VOICE)),
            voice.clone(),
        ),
        (
            "end",
            dextra,
            end,
            Some(dextra.encode_end(FIVE)),
            dsvt_frame(0x45, &AMBE_SILENCE, [0x55, 0x2D, 0x16]),
        ),
        (
            "frame",
            dcs,
            frame(Some(HEADER)),
            Some(dcs.encode_frame(FIVE, &VOICE)),
            dcs_voice(5, &VOICE.ambe, VOICE.slow_data),
        ),
        (
            "end",
            dcs,
            end,
            Some(dcs.encode_end(FIVE)),
            dcs_voice(0x45, &AMBE_SILENCE, [0x55; 3]),
        ),
    ]
    .into_iter()
    .map(|(name, stream, packet, encoded, bytes)| Case {
        name,
        protocol: stream.protocol,
        packet: Packet::Voice(packet),
        encoded: encoded.unwrap_or_default(),
        bytes,
    })
    .collect()
}

fn cases() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    Ok([
        dplus_control()?,
        dextra_control()?,
        dcs_control()?,
        link_answers()?,
        voice(),
    ]
    .into_iter()
    .flatten()
    .collect())
}

#[test]
fn every_packet_is_written_and_read_as_laid_out() -> TestResult {
    for case in cases()? {
        let name = format!("{} of {}", case.name, case.protocol);
        assert_eq!(case.encoded, case.bytes, "bytes of the {name}");
        let mut diagnostics = Vec::new();
        assert_eq!(
            Packet::decode(case.protocol, &case.bytes, &mut diagnostics),
            Ok(case.packet),
            "meaning of the {name}"
        );
        assert_eq!(diagnostics, [], "nothing is unusual in the {name}");
    }
    Ok(())
}

#[test]
fn a_stream_opens_with_five_copies_of_its_header() {
    let [dplus, dextra, dcs] = ProtocolKind::ALL.map(stream);
    let header = dsvt_header();
    assert_eq!(dextra.encode_start(), vec![header.clone(); 5], "DExtra");
    let header = [b"\x3A\x80", header.as_slice()].concat();
    assert_eq!(dplus.encode_start(), vec![header; 5], "DPlus");
    assert_eq!(
        (dcs.encode_header(), dcs.encode_start()),
        (None, Vec::new()),
        "each DCS frame contains the header"
    );
}

#[test]
fn only_dcs_sends_the_flags_of_a_header() {
    let flags = [0x40, 0x01, 0x02];
    let [dplus, dextra, dcs] = ProtocolKind::ALL.map(|protocol| StreamEncoder {
        header: HEADER.with_flags(HeaderFlags::from_bytes(flags)),
        ..stream(protocol)
    });
    let header = dsvt_header();
    assert_eq!(dextra.encode_header(), Some(header.clone()), "DExtra");
    let header = [b"\x3A\x80", header.as_slice()].concat();
    assert_eq!(dplus.encode_header(), Some(header), "DPlus");
    let frame = dcs.encode_frame(FIVE, &VOICE);
    assert_eq!(frame.get(4..7), Some(flags.as_slice()), "DCS");
}

/// `ircDDBGateway` writes a zero where this crate asks for the confirmation.
#[test]
fn the_last_byte_of_a_dextra_link_request_asks_for_a_confirmation() -> TestResult {
    for (last, wants) in [(0, false), (10, false), (11, true), (12, false)] {
        let datagram = with(b"W1AW    BC\0", 10, last)?;
        assert_eq!(
            Packet::decode(ProtocolKind::DExtra, &datagram, &mut NullSink)?,
            Packet::Link {
                station: station()?,
                reflector_module: Module::C,
                wants_unlinked: wants,
            },
            "last byte {last}"
        );
    }
    Ok(())
}

#[test]
fn a_datagram_of_any_other_length_is_unknown() -> TestResult {
    let cases = cases()?;
    for protocol in ProtocolKind::ALL {
        let known: Vec<usize> = cases
            .iter()
            .filter(|case| case.protocol == protocol)
            .map(|case| case.bytes.len())
            .collect();
        for length in (0..=600).filter(|length| !known.contains(length)) {
            assert_eq!(
                Packet::decode(protocol, &vec![0; length], &mut NullSink),
                Err(DecodeError::UnknownPacket { length }),
                "{protocol} datagram of {length} bytes"
            );
        }
    }
    Ok(())
}

/// `bytes` with `byte` at `offset`.
fn with(bytes: &[u8], offset: usize, byte: u8) -> Result<Vec<u8>, String> {
    let mut changed = bytes.to_vec();
    *changed.get_mut(offset).ok_or("offset outside the packet")? = byte;
    Ok(changed)
}

fn assert_refused(protocol: ProtocolKind, datagram: &[u8], error: DecodeError) {
    assert_eq!(
        Packet::decode(protocol, datagram, &mut NullSink),
        Err(error),
        "{protocol} datagram {}",
        datagram.escape_ascii()
    );
}

#[test]
fn a_voice_packet_needs_its_first_bytes_and_a_stream() -> TestResult {
    let [dplus, dextra, dcs] = ProtocolKind::ALL;
    let dextra_frame = dsvt_frame(5, &VOICE.ambe, VOICE.slow_data);
    let dplus_frame = [b"\x1D\x80", dextra_frame.as_slice()].concat();
    let dcs_frame = dcs_voice(5, &VOICE.ambe, VOICE.slow_data);
    let unknown = |length| DecodeError::UnknownPacket { length };
    for (protocol, datagram, error) in [
        // The byte behind the magic is 0x10 in a header and 0x20 in a frame,
        // and each has its own length.
        (dplus, with(&dplus_frame, 6, 0x30)?, unknown(29)),
        (dextra, with(&dextra_frame, 4, 0x30)?, unknown(27)),
        (dextra, with(&dextra_frame, 4, 0x10)?, unknown(27)),
        (dplus, filled(58, &dplus_frame), unknown(58)),
        (
            dplus,
            with(&dplus_frame, 2, b'X')?,
            DecodeError::VoiceMagicMissing { got: *b"XSVT" },
        ),
        (
            dextra,
            with(&dextra_frame, 0, b'X')?,
            DecodeError::VoiceMagicMissing { got: *b"XSVT" },
        ),
        (
            dcs,
            with(&dcs_frame, 3, b'2')?,
            DecodeError::VoiceMagicMissing { got: *b"0002" },
        ),
        (
            dplus,
            with(&with(&dplus_frame, 14, 0)?, 15, 0)?,
            DecodeError::StreamIdZero,
        ),
        (
            dextra,
            with(&with(&dextra_frame, 12, 0)?, 13, 0)?,
            DecodeError::StreamIdZero,
        ),
        (
            dcs,
            with(&with(&dcs_frame, 43, 0)?, 44, 0)?,
            DecodeError::StreamIdZero,
        ),
    ] {
        assert_refused(protocol, &datagram, error);
    }
    Ok(())
}

#[test]
fn a_link_packet_needs_a_callsign_and_modules() -> TestResult {
    let [dplus, dextra, dcs] = ProtocolKind::ALL;
    let link = b"W1AW    BC\0";
    let dcs_link = filled(519, link);
    let unlink = b"W1AW    B \0DCS030  ";
    let answer = b"W1AW    BCACK\0";
    let unlinked = b"DISCONNECTED";
    let no_module = |offset, byte| DecodeError::InvalidModule { offset, byte };
    let no_callsign = |bytes| DecodeError::InvalidCallsign {
        callsign: Callsign::from_wire_bytes(bytes),
    };
    for (protocol, datagram, error) in [
        (
            dplus,
            b"\x05\0\x18\0\x02".to_vec(),
            DecodeError::UnknownControlByte { byte: 2 },
        ),
        (dextra, with(link, 8, b' ')?, no_module(8, b' ')),
        (dextra, with(link, 9, b'c')?, no_module(9, b'c')),
        (dcs, with(&dcs_link, 9, b' ')?, no_module(9, b' ')),
        (dcs, with(unlink, 9, b'C')?, no_module(9, b'C')),
        (dextra, b"W1AW      \0".to_vec(), no_module(8, b' ')),
        (dcs, with(answer, 9, b' ')?, no_module(9, b' ')),
        (dextra, with(link, 7, b'X')?, no_callsign(*b"W1AW   X")),
        (dcs, with(answer, 1, 0x80)?, no_callsign(*b"W\x80AW    ")),
        (dcs, b"        BCACK\0".to_vec(), no_callsign(*b"        ")),
        (
            dextra,
            with(answer, 10, b'X')?,
            DecodeError::UnknownLinkReply { word: *b"XCK" },
        ),
        (
            dextra,
            with(unlinked, 11, b'X')?,
            DecodeError::UnknownPacket { length: 12 },
        ),
        (
            dcs,
            unlinked.to_vec(),
            DecodeError::UnknownPacket { length: 12 },
        ),
    ] {
        assert_refused(protocol, &datagram, error);
    }
    Ok(())
}

#[test]
fn xlxd_ends_a_link_in_its_own_forms() -> TestResult {
    let station = Some(station()?);
    for (protocol, datagram, station) in [
        // `xlxd/src/cdextraprotocol.cpp:538-542`
        (ProtocolKind::DExtra, b"          \0".as_slice(), None),
        // `xlxd/src/cdcsprotocol.cpp:524-533`
        (ProtocolKind::Dcs, b"W1AW    B\0DCS030  \0", station),
    ] {
        assert_eq!(
            Packet::decode(protocol, datagram, &mut NullSink)?,
            Packet::Unlink { station },
            "{protocol}: {}",
            datagram.escape_ascii()
        );
    }
    Ok(())
}

#[test]
fn an_error_shows_the_received_bytes() {
    for (error, text) in [
        (
            DecodeError::UnknownPacket { length: 10 },
            "unknown packet of 10 bytes",
        ),
        (
            DecodeError::UnknownControlByte { byte: 2 },
            "unknown DPlus control byte 0x02",
        ),
        (
            DecodeError::UnknownLinkReply { word: *b"A\0K" },
            "unknown answer to a link request: A\\x00K",
        ),
        (
            DecodeError::InvalidModule {
                offset: 8,
                byte: 0x20,
            },
            "byte 0x20 at offset 8 is no module of a link",
        ),
        (
            DecodeError::InvalidCallsign {
                callsign: Callsign::from_wire_bytes(*b"W1AW   X"),
            },
            "no callsign of a station: W1AW   X",
        ),
        (
            DecodeError::VoiceMagicMissing { got: *b"XSVT" },
            "voice packet begins with [58, 53, 56, 54]",
        ),
        (DecodeError::StreamIdZero, "voice packet of stream 0"),
    ] {
        assert_eq!(error.to_string(), text, "text for {error:?}");
    }
}

#[test]
fn a_poll_keeps_the_received_callsigns() -> TestResult {
    let bytes = b"W1AW\0\x80  \0DCS001\0 ";
    let packet = Packet::decode(ProtocolKind::Dcs, bytes, &mut NullSink)?;
    assert_eq!(
        packet,
        Packet::Poll(Poll::Dcs {
            callsign: Callsign::from_wire_bytes(*b"W1AW\0\x80  "),
            reflector: Callsign::from_wire_bytes(*b"DCS001\0 "),
        }),
        "the bytes of both callsigns"
    );
    let Packet::Poll(poll) = packet else {
        return Err("no poll".into());
    };
    assert_eq!(
        poll.encode(),
        bytes,
        "the answer returns the poll unchanged"
    );
    Ok(())
}

/// `ircDDBGateway` marks the end of a `DCS` stream with the slow data, `xlxd`
/// with a bit of the number.
#[test]
fn one_of_the_two_marks_ends_a_dcs_stream() -> TestResult {
    for (number, slow_data, ends) in [
        (5, [0x55; 3], true),
        (0x45, *b"abc", true),
        (0x45, [0x55; 3], true),
        (5, [0x55, 0x55, 0x54], false),
    ] {
        let datagram = dcs_voice(number, &VOICE.ambe, slow_data);
        let packet = Packet::decode(ProtocolKind::Dcs, &datagram, &mut NullSink)?;
        let end = Packet::Voice(VoicePacket::End {
            stream_id: STREAM,
            seq: number,
        });
        assert_eq!(
            packet == end,
            ends,
            "number {number:#04x} with slow data {slow_data:02X?}"
        );
    }
    Ok(())
}

/// The last packet of a `DPlus` stream is longer than a frame. In one with the
/// length of a frame, the bit for the end is a wrong number.
#[test]
fn the_length_tells_the_end_of_a_dplus_stream() -> TestResult {
    let frame = [
        b"\x1D\x80",
        dsvt_frame(0x45, &VOICE.ambe, VOICE.slow_data).as_slice(),
    ]
    .concat();
    let mut diagnostics = Vec::new();
    assert_eq!(
        Packet::decode(ProtocolKind::DPlus, &frame, &mut diagnostics)?,
        Packet::Voice(VoicePacket::Frame {
            stream_id: STREAM,
            header: None,
            seq: 0x45,
            frame: VOICE,
        }),
        "a packet of 29 bytes is a frame"
    );
    assert_eq!(
        diagnostics,
        [Diagnostic::VoiceSeqOutOfRange {
            protocol: ProtocolKind::DPlus,
            stream_id: STREAM,
            got: 0x45,
        }],
        "its number has no place in a superframe"
    );

    let end = filled(32, &with(&frame, 16, 5)?);
    assert_eq!(
        Packet::decode(ProtocolKind::DPlus, &end, &mut NullSink)?,
        Packet::Voice(VoicePacket::End {
            stream_id: STREAM,
            seq: 5,
        }),
        "a packet of 32 bytes is the end, also without the bit"
    );
    Ok(())
}

#[test]
fn unusual_voice_packets_are_read_and_reported() -> TestResult {
    let flags = |protocol| Diagnostic::HeaderFlagsNonZero {
        protocol,
        flags: HeaderFlags::from_bytes([0x40, 0, 0]),
    };
    let number = |protocol, got| Diagnostic::VoiceSeqOutOfRange {
        protocol,
        stream_id: STREAM,
        got,
    };
    let dextra_frame = |seq| dsvt_frame(seq, &VOICE.ambe, VOICE.slow_data);
    let dcs_frame = |seq| dcs_voice(seq, &VOICE.ambe, VOICE.slow_data);
    let [dplus, dextra, dcs] = ProtocolKind::ALL;
    for (protocol, datagram, expected) in [
        (
            dplus,
            with(&[b"\x3A\x80", dsvt_header().as_slice()].concat(), 17, 0x40)?,
            vec![flags(dplus)],
        ),
        (dextra, with(&dsvt_header(), 15, 0x40)?, vec![flags(dextra)]),
        (dcs, with(&dcs_frame(5), 4, 0x40)?, vec![flags(dcs)]),
        (dextra, dextra_frame(20), vec![]),
        (dextra, dextra_frame(21), vec![number(dextra, 21)]),
        (dextra, dextra_frame(0x54), vec![]),
        (dextra, dextra_frame(0xC7), vec![number(dextra, 0x87)]),
        (dcs, dcs_frame(20), vec![]),
        (dcs, dcs_frame(21), vec![number(dcs, 21)]),
        (dcs, dcs_frame(0xC7), vec![number(dcs, 0x87)]),
        (
            dcs,
            with(&dcs_frame(21), 4, 0x40)?,
            vec![flags(dcs), number(dcs, 21)],
        ),
    ] {
        let mut diagnostics = Vec::new();
        let packet = Packet::decode(protocol, &datagram, &mut diagnostics)?;
        assert!(
            matches!(packet, Packet::Voice(_)),
            "{protocol} packet is read: {packet:?}"
        );
        assert_eq!(
            diagnostics,
            expected,
            "findings about the {protocol} packet {}",
            datagram.escape_ascii()
        );
    }
    Ok(())
}
