//! Voice for members of a module who speak another protocol than the talker.

use dstar_gateway_core::codec::{StreamEncoder, VoicePacket};
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::session::server::ServerEvent;
use dstar_gateway_core::types::{FrameSequence, Module, ProtocolKind};

use super::streams::StreamSource;

/// Voice of a client, sent to the endpoints of the other protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CrossProtocolEvent {
    /// Station that talks.
    pub(crate) source: StreamSource,
    /// Module that the station is linked to.
    pub(crate) module: Module,
    /// What the station sent.
    pub(crate) voice: VoicePacket,
}

/// The voice in an event of a session, if it is about voice.
pub(crate) const fn received_voice(event: &ServerEvent) -> Option<VoicePacket> {
    match *event {
        ServerEvent::ClientStreamStarted {
            stream_id, header, ..
        } => Some(VoicePacket::Header { stream_id, header }),
        ServerEvent::ClientStreamFrame {
            stream_id,
            seq,
            frame,
            ..
        } => Some(VoicePacket::Frame {
            stream_id,
            header: None,
            seq,
            frame,
        }),
        ServerEvent::ClientStreamEnded { stream_id, seq, .. } => {
            Some(VoicePacket::End { stream_id, seq })
        }
        _ => None,
    }
}

/// Encodes a part of a stream for the members who speak `target`.
///
/// `header` is the header of the stream. Returns `None` if the members get
/// nothing: `DCS` has no packet for a header, because each of its voice packets
/// contains it (`xlxd/src/cdcsprotocol.cpp`, `HandleQueue`), and a frame with a
/// number above 20 cannot be sent. An end is always sent, with number 0 if its
/// own is above 20.
pub(crate) fn transcode_voice(
    target: ProtocolKind,
    header: &DstarHeader,
    voice: &VoicePacket,
) -> Option<Vec<u8>> {
    let stream = StreamEncoder {
        protocol: target,
        stream_id: voice.stream_id(),
        header: *header,
    };
    match *voice {
        VoicePacket::Header { .. } => stream.encode_header(),
        VoicePacket::Frame { seq, frame, .. } => {
            Some(stream.encode_frame(FrameSequence::new(seq)?, &frame))
        }
        VoicePacket::End { seq, .. } => {
            let sequence = FrameSequence::new(seq & !0x40).unwrap_or(FrameSequence::ZERO);
            Some(stream.encode_end(sequence))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::codec::Packet;
    use dstar_gateway_core::header::HeaderFlags;
    use dstar_gateway_core::types::{Callsign, StreamId, Suffix};
    use dstar_gateway_core::{NullSink, VoiceFrame};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const STREAM: StreamId = const { StreamId::new(0xCAFE).unwrap() };
    const HEADER: DstarHeader = DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
        rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::EMPTY,
    };

    /// What a member who speaks `target` receives for a part of [`STREAM`].
    fn heard(
        target: ProtocolKind,
        voice: &VoicePacket,
    ) -> Result<Option<Packet>, Box<dyn std::error::Error>> {
        let Some(packet) = transcode_voice(target, &HEADER, voice) else {
            return Ok(None);
        };
        Ok(Some(Packet::decode(target, &packet, &mut NullSink)?))
    }

    const fn frame(header: Option<DstarHeader>, seq: u8) -> VoicePacket {
        VoicePacket::Frame {
            stream_id: STREAM,
            header,
            seq,
            frame: VoiceFrame {
                ambe: [0x11; 9],
                slow_data: [0x22; 3],
            },
        }
    }

    const fn end(seq: u8) -> VoicePacket {
        VoicePacket::End {
            stream_id: STREAM,
            seq,
        }
    }

    #[test]
    fn every_protocol_gets_the_header_once_or_with_every_frame() -> TestResult {
        let start = VoicePacket::Header {
            stream_id: STREAM,
            header: HEADER,
        };
        for (target, packet, in_frame) in [
            (ProtocolKind::DPlus, Some(Packet::Voice(start)), None),
            (ProtocolKind::DExtra, Some(Packet::Voice(start)), None),
            (ProtocolKind::Dcs, None, Some(HEADER)),
        ] {
            assert_eq!(heard(target, &start)?, packet, "start for {target}");
            for seq in [0, 5, 20] {
                assert_eq!(
                    heard(target, &frame(None, seq))?,
                    Some(Packet::Voice(frame(in_frame, seq))),
                    "frame {seq} for {target}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_frame_without_a_place_in_the_superframe_is_not_sent() -> TestResult {
        for target in ProtocolKind::ALL {
            for seq in [21, 0x42, 0xFF] {
                assert_eq!(heard(target, &frame(None, seq))?, None, "{seq}, {target}");
            }
        }
        Ok(())
    }

    #[test]
    fn an_end_is_always_sent_with_its_mark() -> TestResult {
        for target in ProtocolKind::ALL {
            for (received, sent) in [(0x42, 0x42), (20, 0x54), (0x55, 0x40), (0xFF, 0x40)] {
                assert_eq!(
                    heard(target, &end(received))?,
                    Some(Packet::Voice(end(sent))),
                    "received {received:#04X}, for {target}"
                );
            }
        }
        Ok(())
    }
}
