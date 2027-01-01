//! `DExtra`, the protocol of the `XRF` and `XLX` reflectors.
//!
//! `ircDDBGateway/Common/DExtraProtocolHandler.cpp` and
//! `xlxd/src/cdextraprotocol.cpp`.

use crate::bytes::joined;
use crate::types::{Callsign, Module, ProtocolKind, RepeaterIdentity};

use super::reader::Reader;
use super::{DecodeError, Packet, Poll, dsvt, link};

/// A reflector confirms the end of a link, if the station asked for it when it
/// linked.
///
/// `xlxd/src/cdextraprotocol.cpp:176-180` and `:544-548`.
pub const UNLINKED: [u8; 12] = *b"DISCONNECTED";

/// Last byte of a link request that asks for [`UNLINKED`].
///
/// `xlxd/src/cdextraprotocol.cpp:399-402`.
const WANTS_UNLINKED: u8 = 11;

/// A station asks for a link to a module of the reflector, and for
/// [`UNLINKED`] when the link ends.
///
/// The reflector answers with
/// [`encode_link_ack`](super::encode_link_ack) or
/// [`encode_link_nak`](super::encode_link_nak).
///
/// The last byte asks. `ircDDBGateway` ignores it, and sends a zero there
/// itself (`ircDDBGateway/Common/ConnectData.cpp:126-132` and `:290-295`).
#[must_use]
pub const fn encode_link(station: RepeaterIdentity, reflector_module: Module) -> [u8; 11] {
    let [names @ .., _] = link::request(station, Some(reflector_module));
    joined(&[&names, &[WANTS_UNLINKED]])
}

/// A station ends its link.
///
/// `ircDDBGateway` also ends the link of a station with this packet, and puts
/// itself in place of `station`
/// (`ircDDBGateway/Common/DExtraHandler.cpp:446-449`).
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
        // `xlxd` names nobody when it ends a link
        // (`xlxd/src/cdextraprotocol.cpp:538-542`).
        11 if datagram.starts_with(&[b' '; 10]) => Ok(Packet::Unlink { station: None }),
        11 if datagram.get(9) == Some(&b' ') => link::decode_unlink(fields),
        11 => link::decode_link(fields, datagram.last() == Some(&WANTS_UNLINKED)),
        12 if datagram == UNLINKED => Ok(Packet::Unlinked),
        14 => link::decode_reply(fields),
        27 | 56 => dsvt::decode(ProtocolKind::DExtra, fields).map(Packet::Voice),
        _ => Err(fields.unknown()),
    }
}
