//! The stream that each module carries.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use dstar_gateway_core::codec::{StreamEncoder, VoicePacket};
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::types::{FrameSequence, Module, ProtocolKind, StreamId};

/// Station that sends a stream.
///
/// Stations choose the numbers of their streams themselves, so two of them can
/// have the same one at the same time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamSource {
    /// Protocol that the station speaks.
    pub(crate) protocol: ProtocolKind,
    /// Address of the station.
    pub(crate) peer: SocketAddr,
}

/// The stream of a module, as of the part that was followed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FollowedStream {
    /// Header of the stream.
    pub(crate) header: DstarHeader,
    stream_id: StreamId,
    /// Whether the header has to be sent again after this part.
    header_due: bool,
}

impl FollowedStream {
    /// Header packet to send after the part, for the members who speak
    /// `protocol` and joined during the stream.
    ///
    /// It is due after 20 frames and then after every 21
    /// (`xlxd/src/cdplusprotocol.cpp:318`). `DCS` has no such packet.
    pub(crate) fn repeated_header(&self, protocol: ProtocolKind) -> Option<Vec<u8>> {
        if !self.header_due {
            return None;
        }
        let stream = StreamEncoder {
            protocol,
            stream_id: self.stream_id,
            header: self.header,
        };
        stream.encode_header()
    }
}

/// The streams of all modules, at most one for each.
///
/// The station that starts a stream first has the module until the stream ends
/// or stalls. What other stations send to the module in the meantime goes to
/// nobody.
#[derive(Debug, Default)]
pub(crate) struct ActiveStreams(HashMap<Module, ActiveStream>);

#[derive(Debug)]
struct ActiveStream {
    source: StreamSource,
    stream_id: StreamId,
    header: DstarHeader,
    /// Place in the superframe by the number of received frames, whatever
    /// their sequence bytes say.
    position: FrameSequence,
    last_heard: Instant,
}

impl ActiveStream {
    fn is(&self, source: StreamSource, stream_id: StreamId) -> bool {
        self.source == source && self.stream_id == stream_id
    }

    const fn followed(&self, header_due: bool) -> FollowedStream {
        FollowedStream {
            header: self.header,
            stream_id: self.stream_id,
            header_due,
        }
    }
}

impl ActiveStreams {
    /// Takes the next part of a stream that `source` sends to `module`.
    ///
    /// A header starts a stream and replaces an earlier one of the same station.
    /// Returns `None` if another station has the module, or if the stream has
    /// not started.
    pub(crate) fn follow(
        &mut self,
        module: Module,
        source: StreamSource,
        voice: &VoicePacket,
        now: Instant,
    ) -> Option<FollowedStream> {
        let stream_id = voice.stream_id();
        match voice {
            VoicePacket::Header { header, .. } => {
                let current = self.0.get(&module);
                if current.is_some_and(|stream| stream.source != source) {
                    return None;
                }
                let stream = ActiveStream {
                    source,
                    stream_id,
                    header: *header,
                    position: FrameSequence::ZERO,
                    last_heard: now,
                };
                let followed = stream.followed(false);
                let _replaced = self.0.insert(module, stream);
                Some(followed)
            }
            VoicePacket::Frame { .. } => {
                let stream = self
                    .0
                    .get_mut(&module)
                    .filter(|stream| stream.is(source, stream_id))?;
                stream.position = stream.position.next();
                stream.last_heard = stream.last_heard.max(now);
                Some(stream.followed(stream.position.next() == FrameSequence::ZERO))
            }
            VoicePacket::End { .. } => {
                if !self.0.get(&module)?.is(source, stream_id) {
                    return None;
                }
                let stream = self.0.remove(&module)?;
                Some(stream.followed(false))
            }
        }
    }

    /// Forgets every stream that has been silent for `timeout`.
    pub(crate) fn expire(&mut self, now: Instant, timeout: Duration) {
        self.0.retain(|module, stream| {
            let silent = now.saturating_duration_since(stream.last_heard) >= timeout;
            if silent {
                tracing::info!(
                    %module,
                    stream_id = %stream.stream_id,
                    source = ?stream.source,
                    "gave up on a stream without an end"
                );
            }
            !silent
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::header::HeaderFlags;
    use dstar_gateway_core::types::{Callsign, Suffix};
    use dstar_gateway_core::voice::VoiceFrame;
    use std::net::{IpAddr, Ipv4Addr};

    const FIRST: StreamSource = StreamSource {
        protocol: ProtocolKind::DExtra,
        peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001),
    };
    const STREAM: StreamId = const { StreamId::new(0x1234).unwrap() };
    const TIMEOUT: Duration = Duration::from_secs(2);

    fn header(my_call: [u8; 8]) -> DstarHeader {
        DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(my_call),
            my_suffix: Suffix::EMPTY,
        }
    }

    fn start(my_call: [u8; 8]) -> VoicePacket {
        VoicePacket::Header {
            stream_id: STREAM,
            header: header(my_call),
        }
    }

    fn frame(seq: u8) -> VoicePacket {
        VoicePacket::Frame {
            stream_id: STREAM,
            header: None,
            seq,
            frame: VoiceFrame::silence(),
        }
    }

    const END: VoicePacket = VoicePacket::End {
        stream_id: STREAM,
        seq: 0x40,
    };

    /// What follows from a part of [`STREAM`] that needs no header.
    fn followed(my_call: [u8; 8]) -> FollowedStream {
        FollowedStream {
            header: header(my_call),
            stream_id: STREAM,
            header_due: false,
        }
    }

    /// Streams with one of [`FIRST`] on module C.
    fn started(now: Instant) -> ActiveStreams {
        let mut streams = ActiveStreams::default();
        assert_eq!(
            streams.follow(Module::C, FIRST, &start(*b"W1AW    "), now),
            Some(followed(*b"W1AW    ")),
            "a free module takes the stream"
        );
        streams
    }

    #[test]
    fn frames_and_ends_need_a_start() {
        let now = Instant::now();
        let mut streams = ActiveStreams::default();
        for voice in [frame(0), END] {
            assert_eq!(
                streams.follow(Module::C, FIRST, &voice, now),
                None,
                "nothing has started: {voice:?}"
            );
        }

        let mut streams = started(now);
        assert_eq!(
            streams.follow(Module::D, FIRST, &frame(0), now),
            None,
            "the stream is on another module"
        );
        let ended = streams.follow(Module::C, FIRST, &END, now);
        assert!(ended.is_some(), "the end belongs to the stream");
        assert_eq!(
            streams.follow(Module::C, FIRST, &frame(1), now),
            None,
            "the stream has ended"
        );
    }

    #[test]
    fn the_header_is_due_after_20_frames_and_then_after_every_21() {
        let now = Instant::now();
        let mut streams = started(now);
        let due: Vec<usize> = (1..=70)
            .filter(|_| {
                // The number that the station sends does not matter.
                let followed = streams.follow(Module::C, FIRST, &frame(0xFF), now);
                followed.is_some_and(|stream| stream.header_due)
            })
            .collect();
        assert_eq!(due, [20, 41, 62], "frames after which it is due");
    }

    #[test]
    fn a_due_header_is_a_packet_of_the_protocol_that_the_members_speak() {
        let due = FollowedStream {
            header: header(*b"W1AW    "),
            stream_id: STREAM,
            header_due: true,
        };
        let not_due = FollowedStream {
            header_due: false,
            ..due
        };
        for (protocol, length) in [
            (ProtocolKind::DPlus, Some(58)),
            (ProtocolKind::DExtra, Some(56)),
            (ProtocolKind::Dcs, None),
        ] {
            let packet = due.repeated_header(protocol);
            assert_eq!(packet.map(|packet| packet.len()), length, "{protocol}");
            assert_eq!(not_due.repeated_header(protocol), None, "{protocol}");
        }
    }

    #[test]
    fn a_module_follows_the_station_that_started_first() {
        let now = Instant::now();
        let other_address = StreamSource {
            peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30002),
            ..FIRST
        };
        let other_protocol = StreamSource {
            protocol: ProtocolKind::Dcs,
            ..FIRST
        };
        for other in [other_address, other_protocol] {
            let mut streams = started(now);
            for voice in [start(*b"N0CALL  "), frame(0), END] {
                assert_eq!(
                    streams.follow(Module::C, other, &voice, now),
                    None,
                    "{other:?} uses the same number for {voice:?}"
                );
            }
            assert_eq!(
                streams.follow(Module::C, FIRST, &frame(0), now),
                Some(followed(*b"W1AW    ")),
                "the first stream goes on with its own header"
            );
            let ended = streams.follow(Module::C, FIRST, &END, now);
            assert!(ended.is_some(), "the end belongs to the stream");
            assert!(
                streams
                    .follow(Module::C, other, &start(*b"N0CALL  "), now)
                    .is_some(),
                "the module is free again"
            );
        }
    }

    #[test]
    fn a_station_that_starts_again_replaces_its_stream() {
        let now = Instant::now();
        let mut streams = started(now);
        for seq in 0..19 {
            let followed = streams.follow(Module::C, FIRST, &frame(seq), now);
            assert!(followed.is_some(), "frame {seq}");
        }
        assert_eq!(
            streams.follow(Module::C, FIRST, &start(*b"N0CALL  "), now),
            Some(followed(*b"N0CALL  ")),
            "the new header counts"
        );
        assert_eq!(
            streams.follow(Module::C, FIRST, &frame(19), now),
            Some(followed(*b"N0CALL  ")),
            "the frames count from the start"
        );

        let other_stream = VoicePacket::Header {
            stream_id: const { StreamId::new(0x4321).unwrap() },
            header: header(*b"N0CALL  "),
        };
        let followed = streams.follow(Module::C, FIRST, &other_stream, now);
        assert!(followed.is_some(), "the station has the module");
        for voice in [frame(0), END] {
            assert_eq!(
                streams.follow(Module::C, FIRST, &voice, now),
                None,
                "the first stream is over: {voice:?}"
            );
        }
    }

    #[test]
    fn a_silent_stream_frees_its_module() {
        let begin = Instant::now();
        let mut streams = started(begin);
        let last = begin + Duration::from_secs(1);
        for (seq, now) in [(0, last), (1, begin)] {
            let followed = streams.follow(Module::C, FIRST, &frame(seq), now);
            assert!(followed.is_some(), "frame {seq}");
        }
        streams.expire(begin + TIMEOUT, TIMEOUT);
        let followed = streams.follow(Module::C, FIRST, &frame(2), last);
        assert!(
            followed.is_some(),
            "an earlier time does not shorten the wait"
        );
        streams.expire(last + TIMEOUT, TIMEOUT);
        let followed = streams.follow(Module::C, FIRST, &frame(3), last);
        assert_eq!(followed, None, "the stream was silent for too long");
    }
}
