//! `DExtra`, the protocol of the `XRF` and `XLX` reflectors.
//!
//! `ircDDBGateway/Common/DExtraProtocolHandler.cpp` and
//! `xlxd/src/cdextraprotocol.cpp`.

use crate::bytes::joined;
use crate::types::{Callsign, Module, ProtocolKind, RepeaterIdentity};

use super::reader::Reader;
use super::{DecodeError, Packet, Poll, dsvt, link};

/// A station asks for a link to a module of the reflector.
///
/// The reflector answers with
/// [`encode_link_ack`](super::encode_link_ack) or
/// [`encode_link_nak`](super::encode_link_nak).
#[must_use]
pub const fn encode_link(station: RepeaterIdentity, reflector_module: Module) -> [u8; 11] {
    link::request(station, Some(reflector_module))
}

/// A station ends its link.
#[must_use]
pub const fn encode_unlink(station: RepeaterIdentity) -> [u8; 11] {
    link::request(station, None)
}

/// Keepalive: the callsign and a zero.
///
/// `ircDDBGateway/Common/PollData.cpp:155-168`.
pub(super) const fn poll(callsign: Callsign) -> [u8; 9] {
    joined(&[callsign.as_bytes()])
}

pub(super) fn decode(datagram: &[u8]) -> Result<Packet, DecodeError> {
    let mut fields = Reader::new(datagram);
    match datagram.len() {
        9 => Ok(Packet::Poll(Poll::DExtra {
            callsign: Callsign::from_wire_bytes(fields.take()?),
        })),
        11 if datagram.get(9) == Some(&b' ') => link::decode_unlink(fields),
        11 => link::decode_link(fields),
        14 => link::decode_reply(fields),
        27 | 56 => dsvt::decode(ProtocolKind::DExtra, fields).map(Packet::Voice),
        _ => Err(fields.unknown()),
    }
}
