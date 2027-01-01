//! `DCS`, the protocol of the `DCS` reflectors.
//!
//! It has no header packets: each voice packet contains the header.
//!
//! | Bytes | Voice packet |
//! |-------|--------------|
//! | 0..4 | `0001` |
//! | 4..43 | header without its CRC |
//! | 43..45 | number of the stream, low byte first |
//! | 45 | number of the frame, with the bit `0x40` in the last packet |
//! | 46..55 | voice |
//! | 55..58 | slow data, `55 55 55` in the last packet |
//! | 58..61 | counter of the sender, written as zeros |
//! | 61..64 | `01 00 21` |
//! | 64..100 | text of up to 20 characters, written as zeros |
//!
//! The name of the reflector stands in bytes 11..19 of the packets that begin
//! and end a link, and in bytes 9..17 of the keepalive of a station.
//!
//! `ircDDBGateway/Common/DCSProtocolHandler.cpp` and
//! `xlxd/src/cdcsprotocol.cpp`; for voice
//! `ircDDBGateway/Common/AMBEData.cpp:391-431` and
//! `ircDDBGateway/Common/HeaderData.cpp:515-529`.

use crate::bytes::joined;
use crate::header::DstarHeader;
use crate::types::{Callsign, DcsReflector, Module, RepeaterIdentity, StreamId};
use crate::voice::VoiceFrame;

use super::reader::Reader;
use super::voice::{END_MARK, LAST};
use super::{DecodeError, Packet, Poll, VoicePacket, link};

const VOICE_MAGIC: [u8; 4] = *b"0001";

/// Kind of station, which its link request tells the reflector.
///
/// `ircDDBGateway/Common/ConnectData.cpp:344-358`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GatewayType {
    /// Repeater.
    Repeater,
    /// Hotspot.
    Hotspot,
    /// USB dongle.
    Dongle,
    /// `STARnet` group.
    StarNet,
}

impl GatewayType {
    const fn name(self) -> &'static [u8] {
        match self {
            Self::Repeater => b"REPEATER",
            Self::Hotspot => b"HOTSPOT",
            Self::Dongle => b"DONGLE",
            Self::StarNet => b"STARNET",
        }
    }
}

/// A station asks for a link to a module of the reflector.
///
/// The reflector answers with
/// [`encode_link_ack`](super::encode_link_ack) or
/// [`encode_link_nak`](super::encode_link_nak).
///
/// The last 500 bytes are a web page for the reflector to show. This one is
/// shorter than that of `ircDDBGateway`
/// (`ircDDBGateway/Common/ConnectData.cpp:337-363`) and names only the kind of
/// station.
#[must_use]
pub fn encode_link(
    station: RepeaterIdentity,
    reflector_module: Module,
    reflector: DcsReflector,
    gateway: GatewayType,
) -> [u8; 519] {
    joined(&[
        &link::request(station, Some(reflector_module)),
        Callsign::from(reflector).as_bytes(),
        br#"<table border="0" width="95%"><tr><td>"#,
        gateway.name(),
        b"</td></tr></table>",
    ])
}

/// A station ends its link.
///
/// The reflector answers with [`encode_link_nak`](super::encode_link_nak) and
/// an empty module.
///
/// `ircDDBGateway/Common/ConnectData.cpp:366-372`.
#[must_use]
pub fn encode_unlink(station: RepeaterIdentity, reflector: DcsReflector) -> [u8; 19] {
    joined(&[
        &link::request(station, None),
        Callsign::from(reflector).as_bytes(),
    ])
}

/// A reflector tells a station that the link is alive.
///
/// `reflector` holds the module to which the station is linked.
///
/// This is the form of `EncodeKeepAlivePacket(CBuffer*, CClient*)` in
/// `xlxd/src/cdcsprotocol.cpp`. `ircDDBGateway` takes no other packet as a sign
/// of life of a link that it has opened
/// (`ircDDBGateway/Common/PollData.cpp:170-204`).
#[must_use]
pub fn encode_keepalive(reflector: RepeaterIdentity, station: RepeaterIdentity) -> [u8; 22] {
    let module = station.module.as_byte();
    joined(&[
        Callsign::from(reflector).as_bytes(),
        b" ",
        station.callsign.as_bytes(),
        &[module, module, 0x0A, 0x00, b' ', b' '],
    ])
}

/// Keepalive: the callsign of the station, a zero, the callsign of the
/// reflector.
///
/// `ircDDBGateway/Common/PollData.cpp:170-186` and
/// `xlxd/src/cdcsprotocol.cpp:411`.
pub(super) const fn poll(callsign: Callsign, reflector: Callsign) -> [u8; 17] {
    joined(&[callsign.as_bytes(), &[0], reflector.as_bytes()])
}

/// A voice packet. `number` contains the mark of the last one.
pub(super) const fn frame(
    stream_id: StreamId,
    header: &DstarHeader,
    number: u8,
    frame: &VoiceFrame,
) -> [u8; 100] {
    joined(&[
        &VOICE_MAGIC,
        &header.fields(),
        &stream_id.get().to_le_bytes(),
        &[number],
        &frame.to_bytes(),
        &[0, 0, 0, 0x01, 0x00, 0x21],
    ])
}

pub(super) fn decode(datagram: &[u8]) -> Result<Packet, DecodeError> {
    let mut fields = Reader::new(datagram);
    match datagram.len() {
        14 => link::decode_reply(fields),
        17 => {
            let (callsign, reflector) = decode_callsigns(&mut fields)?;
            Ok(Packet::Poll(Poll::Dcs {
                callsign,
                reflector,
            }))
        }
        19 => link::decode_unlink(fields),
        22 => {
            let (reflector, callsign) = decode_callsigns(&mut fields)?;
            Ok(Packet::Poll(Poll::Dcs {
                callsign,
                reflector,
            }))
        }
        100 => decode_voice(fields).map(Packet::Voice),
        519 => link::decode_link(fields, false),
        _ => Err(fields.unknown()),
    }
}

/// Reads the two callsigns of a keepalive, and the byte between them.
fn decode_callsigns(fields: &mut Reader<'_>) -> Result<(Callsign, Callsign), DecodeError> {
    let first = fields.take()?;
    let [_between] = fields.take()?;
    let second = fields.take()?;
    Ok((
        Callsign::from_wire_bytes(first),
        Callsign::from_wire_bytes(second),
    ))
}

/// Reads a voice packet. `xlxd` marks the last one with the bit `0x40`
/// (`xlxd/src/cdcsprotocol.cpp:558`), `ircDDBGateway` with the slow data.
fn decode_voice(mut fields: Reader<'_>) -> Result<VoicePacket, DecodeError> {
    let got = fields.take()?;
    if got != VOICE_MAGIC {
        return Err(DecodeError::VoiceMagicMissing { got });
    }
    let header = DstarHeader::from_fields(&fields.take()?);
    let stream_id = fields.take_stream_id()?;
    let [seq] = fields.take()?;
    let frame = fields.take_frame()?;
    if seq & LAST != 0 || frame.slow_data == END_MARK {
        return Ok(VoicePacket::End { stream_id, seq });
    }
    Ok(VoicePacket::Frame {
        stream_id,
        header: Some(header),
        seq,
        frame,
    })
}
