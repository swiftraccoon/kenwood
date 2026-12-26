//! `DPlus`, the protocol of the `REF` reflectors.
//!
//! A station logs in over TCP first; [`parse_auth_response`] reads the answer.
//! It links in two steps: the reflector returns [`LINK1`], and answers the
//! packet of [`encode_link2`] with the one of [`encode_link2_reply`].
//!
//! `ircDDBGateway/Common/DPlusProtocolHandler.cpp` and
//! `xlxd/src/cdplusprotocol.cpp`.

pub use auth::{AuthResponseError, parse_auth_response};

use crate::bytes::joined;
use crate::header::DstarHeader;
use crate::types::{Callsign, ProtocolKind, RoutingCallsign, StreamId};
use crate::voice::VoiceFrame;

use super::reader::Reader;
use super::voice::END_FRAME;
use super::{DecodeError, Link2Result, Packet, Poll, dsvt};

mod auth;

/// A station asks for a link, or the reflector lets it go on.
///
/// `ircDDBGateway/Common/ConnectData.cpp:441-447` and
/// `xlxd/src/cdplusprotocol.cpp:430`.
pub const LINK1: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x01];

/// A station ends its link, or the reflector confirms the end.
///
/// `ircDDBGateway/Common/ConnectData.cpp:475-481` and
/// `xlxd/src/cdplusprotocol.cpp:447-451`.
pub const UNLINK: [u8; 5] = [0x05, 0x00, 0x18, 0x00, 0x00];

/// Keepalive.
///
/// `ircDDBGateway/Common/PollData.cpp:145-160` and
/// `xlxd/src/cdplusprotocol.cpp:529-533`.
pub(super) const POLL: [u8; 3] = [0x03, 0x60, 0x00];

const ACCEPT: [u8; 4] = *b"OKRW";
const BUSY: [u8; 4] = *b"BUSY";

/// A station names itself in the second step of a link request.
///
/// `ircDDBGateway/Common/ConnectData.cpp:449-473`.
#[must_use]
pub const fn encode_link2(callsign: RoutingCallsign) -> [u8; 28] {
    let callsign: [u8; 16] = joined(&[callsign.as_bytes().trim_ascii_end()]);
    joined(&[&[0x1C, 0xC0, 0x04, 0x00], &callsign, b"DV019999"])
}

/// The reflector answers the second step of a link request.
///
/// `xlxd/src/cdplusprotocol.cpp:535-545` and
/// `ircDDBGateway/Common/ConnectData.cpp:251-259`.
#[must_use]
pub const fn encode_link2_reply(result: Link2Result) -> [u8; 8] {
    let word = match result {
        Link2Result::Accept => ACCEPT,
        Link2Result::Busy => BUSY,
        Link2Result::Unknown { reply } => reply,
    };
    joined(&[&[0x08, 0xC0, 0x04, 0x00], &word])
}

/// `ircDDBGateway/Common/HeaderData.cpp:637-684`.
pub(super) fn header(stream_id: StreamId, header: &DstarHeader) -> [u8; 58] {
    joined(&[&[0x3A, 0x80], &dsvt::header(stream_id, header)])
}

/// `ircDDBGateway/Common/AMBEData.cpp:347-388`.
pub(super) const fn frame(stream_id: StreamId, number: u8, frame: &VoiceFrame) -> [u8; 29] {
    joined(&[&[0x1D, 0x80], &dsvt::frame(stream_id, number, frame)])
}

/// The last packet of a stream, which is three bytes longer than a frame.
///
/// `ircDDBGateway/Common/AMBEData.cpp:380-388`.
pub(super) const fn end(stream_id: StreamId, number: u8) -> [u8; 32] {
    joined(&[
        &[0x20, 0x80],
        &dsvt::frame(stream_id, number, &END_FRAME),
        &[0x55, 0xC8, 0x7A],
    ])
}

pub(super) fn decode(datagram: &[u8]) -> Result<Packet, DecodeError> {
    let mut fields = Reader::new(datagram);
    match datagram.len() {
        3 => Ok(Packet::Poll(Poll::DPlus)),
        5 => match fields.take()? {
            [_, _, _, _, 0x01] => Ok(Packet::Link1),
            [_, _, _, _, 0x00] => Ok(Packet::Unlink { station: None }),
            [_, _, _, _, byte] => Err(DecodeError::UnknownControlByte { byte }),
        },
        8 => {
            let [_, _, _, _, word @ ..]: [u8; 8] = fields.take()?;
            let result = match word {
                ACCEPT => Link2Result::Accept,
                BUSY => Link2Result::Busy,
                reply => Link2Result::Unknown { reply },
            };
            Ok(Packet::Link2Reply { result })
        }
        28 => {
            let _length_and_type: [u8; 4] = fields.take()?;
            // Zeros fill the callsign up here, spaces everywhere else.
            let callsign: [u8; 8] = fields.take()?;
            let callsign = callsign.map(|byte| if byte == 0 { b' ' } else { byte });
            Ok(Packet::Link2 {
                callsign: Callsign::from_wire_bytes(callsign),
            })
        }
        29 | 32 | 58 => {
            let _length_and_type: [u8; 2] = fields.take()?;
            dsvt::decode(ProtocolKind::DPlus, fields).map(Packet::Voice)
        }
        _ => Err(fields.unknown()),
    }
}
