//! Packets for the tests of both sessions.
//!
//! The station is module B of `W1AW`, the reflector module C of `DCS030`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use crate::bytes::joined;
use crate::codec::StreamEncoder;
use crate::header::{DstarHeader, HeaderFlags};
use crate::types::{Callsign, FrameSequence, ProtocolKind, StreamId, Suffix};
use crate::voice::VoiceFrame;

/// Address of the other side.
pub(super) const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001);

/// Packets of a link, written out by hand.
pub(super) struct Link {
    pub(super) protocol: ProtocolKind,
    /// The requests of the station, each with the answer that accepts it.
    pub(super) steps: &'static [(&'static [u8], &'static [u8])],
    /// The answer to the last request that refuses it.
    pub(super) refusal: &'static [u8],
    /// A poll, which is its own answer.
    pub(super) poll: &'static [u8],
    /// The request of the station for the end of the link.
    pub(super) unlink: &'static [u8],
    /// How often the station sends it at a time.
    pub(super) unlink_copies: usize,
    /// The answer to `unlink`.
    pub(super) unlinked: &'static [u8],
}

const DCS_LINK: [u8; 519] = joined(&[
    b"W1AW    BC\0DCS030  <table border=\"0\" width=\"95%\"><tr><td>DONGLE</td></tr></table>",
]);

pub(super) const LINKS: [Link; 3] = [
    Link {
        protocol: ProtocolKind::DPlus,
        steps: &[
            (b"\x05\0\x18\0\x01", b"\x05\0\x18\0\x01"),
            (
                b"\x1C\xC0\x04\0W1AW\0\0\0\0\0\0\0\0\0\0\0\0DV019999",
                b"\x08\xC0\x04\0OKRW",
            ),
        ],
        refusal: b"\x08\xC0\x04\0BUSY",
        poll: b"\x03\x60\0",
        unlink: b"\x05\0\x18\0\0",
        unlink_copies: 2,
        unlinked: b"\x05\0\x18\0\0",
    },
    Link {
        protocol: ProtocolKind::DExtra,
        steps: &[(b"W1AW    BC\x0B", b"W1AW    BCACK\0")],
        refusal: b"W1AW    BCNAK\0",
        poll: b"W1AW    \0",
        unlink: b"W1AW    B \0",
        unlink_copies: 2,
        unlinked: b"DISCONNECTED",
    },
    Link {
        protocol: ProtocolKind::Dcs,
        steps: &[(&DCS_LINK, b"W1AW    BCACK\0")],
        refusal: b"W1AW    BCNAK\0",
        poll: b"W1AW    \0DCS030  ",
        unlink: b"W1AW    B \0DCS030  ",
        unlink_copies: 1,
        unlinked: b"W1AW    B NAK\0",
    },
];

/// LINK2 of another station than `W1AW`.
pub(super) const LINK2_OF_ANOTHER: &[u8] = b"\x1C\xC0\x04\0N0CALL\0\0\0\0\0\0\0\0\0\0DV019999";

pub(super) const FIRST: StreamId = StreamId::new(0x1234).unwrap();
pub(super) const SECOND: StreamId = StreamId::new(0x5678).unwrap();

pub(super) const HEADER: DstarHeader = DstarHeader {
    flags: HeaderFlags::NONE,
    rpt2: Callsign::from_wire_bytes(*b"DCS030 C"),
    rpt1: Callsign::from_wire_bytes(*b"W1AW   B"),
    ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
    my_call: Callsign::from_wire_bytes(*b"W1AW    "),
    my_suffix: Suffix::from_wire_bytes(*b"TEST"),
};

pub(super) const FRAME: VoiceFrame = VoiceFrame {
    ambe: [0x11; 9],
    slow_data: [0x22; 3],
};

pub(super) const fn stream(protocol: ProtocolKind, stream_id: StreamId) -> StreamEncoder {
    StreamEncoder {
        protocol,
        stream_id,
        header: HEADER,
    }
}

/// The packet that starts `stream`: the header, or in `DCS` the first frame.
pub(super) fn opening(stream: StreamEncoder) -> Vec<u8> {
    stream
        .encode_header()
        .unwrap_or_else(|| stream.encode_frame(FrameSequence::ZERO, &FRAME))
}

/// The numbers of a superframe.
pub(super) fn superframe() -> impl Iterator<Item = FrameSequence> {
    (0..=20).filter_map(FrameSequence::new)
}

pub(super) const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}
