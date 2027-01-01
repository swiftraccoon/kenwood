//! Read a datagram with every protocol, and write the packet again.
#![no_main]

use dstar_gateway_core::codec::dcs::GatewayType;
use dstar_gateway_core::codec::{
    Packet, StreamEncoder, VoicePacket, dcs, dextra, dplus, encode_link_ack, encode_link_nak,
};
use dstar_gateway_core::{
    Callsign, DcsReflector, DstarHeader, FrameSequence, HeaderFlags, NullSink, ProtocolKind,
    RoutingCallsign, Suffix,
};
use libfuzzer_sys::fuzz_target;

/// Header for the frames of `DPlus` and `DExtra`, which do not contain it.
const HEADER: DstarHeader = DstarHeader {
    flags: HeaderFlags::NONE,
    rpt2: Callsign::from_wire_bytes(*b"DCS030 C"),
    rpt1: Callsign::from_wire_bytes(*b"W1AW   B"),
    ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
    my_call: Callsign::from_wire_bytes(*b"W1AW    "),
    my_suffix: Suffix::EMPTY,
};

/// Writes `packet` in the form that a station or a reflector sends.
///
/// `None` for a packet that was read although this crate never sends it.
fn encode(protocol: ProtocolKind, packet: Packet) -> Option<Vec<u8>> {
    let reflector: DcsReflector = "DCS030".parse().ok()?;
    let is_dcs = protocol == ProtocolKind::Dcs;
    match packet {
        Packet::Link1 => Some(dplus::LINK1.to_vec()),
        Packet::Link2 { callsign } => {
            let callsign = RoutingCallsign::try_from(callsign).ok()?;
            Some(dplus::encode_link2(callsign).to_vec())
        }
        Packet::Link2Reply { result } => Some(dplus::encode_link2_reply(result).to_vec()),
        Packet::Link {
            station,
            reflector_module,
            wants_unlinked: true,
        } => Some(dextra::encode_link(station, reflector_module).to_vec()),
        Packet::Link {
            station,
            reflector_module: module,
            wants_unlinked: false,
        } if is_dcs => {
            Some(dcs::encode_link(station, module, reflector, GatewayType::Dongle).to_vec())
        }
        Packet::LinkAck {
            station,
            reflector_module,
        } => Some(encode_link_ack(station, reflector_module).to_vec()),
        Packet::LinkNak {
            station,
            reflector_module,
        } => Some(encode_link_nak(station, reflector_module).to_vec()),
        Packet::Unlink { station: None } if protocol == ProtocolKind::DPlus => {
            Some(dplus::UNLINK.to_vec())
        }
        Packet::Unlink {
            station: Some(station),
        } => Some(if is_dcs {
            dcs::encode_unlink(station, reflector).to_vec()
        } else {
            dextra::encode_unlink(station).to_vec()
        }),
        Packet::Unlinked => Some(dextra::UNLINKED.to_vec()),
        Packet::Poll(poll) => Some(poll.encode()),
        Packet::Voice(voice) => encode_voice(protocol, voice),
        _ => None,
    }
}

fn encode_voice(protocol: ProtocolKind, voice: VoicePacket) -> Option<Vec<u8>> {
    let stream = StreamEncoder {
        protocol,
        stream_id: voice.stream_id(),
        header: voice.header().unwrap_or(HEADER),
    };
    match voice {
        VoicePacket::Header { header, .. } if header.flags == HeaderFlags::NONE => {
            stream.encode_header()
        }
        VoicePacket::Header { .. } => None,
        VoicePacket::Frame { seq, frame, .. } => {
            Some(stream.encode_frame(FrameSequence::new(seq)?, &frame))
        }
        VoicePacket::End { seq, .. } => {
            Some(stream.encode_end(FrameSequence::new(seq.checked_sub(0x40)?)?))
        }
    }
}

fuzz_target!(|datagram: &[u8]| {
    for protocol in ProtocolKind::ALL {
        let Ok(packet) = Packet::decode(protocol, datagram, &mut NullSink) else {
            continue;
        };
        if let Some(written) = encode(protocol, packet) {
            assert_eq!(
                Packet::decode(protocol, &written, &mut NullSink),
                Ok(packet),
                "{protocol}: the written packet says the same"
            );
        }
    }
});
