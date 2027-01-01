//! A station that speaks one protocol, for the tests of the reflector.

use dstar_gateway_core::codec::{Poll, StreamEncoder, dcs, dextra, dplus};
use dstar_gateway_core::header::{DstarHeader, HeaderFlags};
use dstar_gateway_core::types::{
    Callsign, DcsReflector, FrameSequence, Module, ProtocolKind, RepeaterIdentity, RoutingCallsign,
    StreamId, Suffix,
};
use dstar_gateway_core::voice::VoiceFrame;

/// Reflector that the packets of a DCS station name.
fn reflector() -> DcsReflector {
    let Ok(reflector) = "DCS030".parse() else {
        unreachable!()
    };
    reflector
}

/// Stream of [`Station::transmission`].
pub(crate) const STREAM: StreamId = const { StreamId::new(0x4242).unwrap() };

/// Station that links its module B, and the packets that it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Station {
    pub(crate) protocol: ProtocolKind,
    pub(crate) callsign: RoutingCallsign,
}

impl Station {
    pub(crate) const fn new(protocol: ProtocolKind, callsign: [u8; 7]) -> Self {
        match RoutingCallsign::from_padded_bytes(callsign) {
            Ok(callsign) => Self { protocol, callsign },
            Err(_) => unreachable!(),
        }
    }

    const fn identity(self) -> RepeaterIdentity {
        RepeaterIdentity {
            callsign: self.callsign,
            module: Module::B,
        }
    }

    /// Packets that link the station to `module`, to be sent one after the
    /// other. `DPlus` packets do not name the module.
    pub(crate) fn link(self, module: Module) -> Vec<Vec<u8>> {
        let station = self.identity();
        match self.protocol {
            ProtocolKind::DPlus => vec![
                dplus::LINK1.to_vec(),
                dplus::encode_link2(self.callsign).to_vec(),
            ],
            ProtocolKind::DExtra => vec![dextra::encode_link(station, module).to_vec()],
            ProtocolKind::Dcs => {
                let gateway = dcs::GatewayType::Repeater;
                vec![dcs::encode_link(station, module, reflector(), gateway).to_vec()]
            }
        }
    }

    pub(crate) fn unlink(self) -> Vec<u8> {
        let station = self.identity();
        match self.protocol {
            ProtocolKind::DPlus => dplus::UNLINK.to_vec(),
            ProtocolKind::DExtra => dextra::encode_unlink(station).to_vec(),
            ProtocolKind::Dcs => dcs::encode_unlink(station, reflector()).to_vec(),
        }
    }

    pub(crate) fn poll(self) -> Vec<u8> {
        let callsign = self.callsign.into();
        let poll = match self.protocol {
            ProtocolKind::DPlus => Poll::DPlus,
            ProtocolKind::DExtra => Poll::DExtra { callsign },
            ProtocolKind::Dcs => Poll::Dcs {
                callsign,
                reflector: reflector().into(),
            },
        };
        poll.encode()
    }

    /// Header of every stream of the station.
    pub(crate) fn header(self) -> DstarHeader {
        DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"DCS030 G"),
            rpt1: Callsign::from_wire_bytes(*b"DCS030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: self.callsign.into(),
            my_suffix: Suffix::EMPTY,
        }
    }

    fn stream(self, stream_id: StreamId) -> StreamEncoder {
        StreamEncoder {
            protocol: self.protocol,
            stream_id,
            header: self.header(),
        }
    }

    /// First packet of a stream: one copy of the header, or for `DCS` the first
    /// frame.
    pub(crate) fn start(self, stream_id: StreamId) -> Vec<u8> {
        self.stream(stream_id)
            .encode_header()
            .unwrap_or_else(|| self.frame(stream_id, 0))
    }

    /// Voice of the frame at `index`, which repeats the index.
    pub(crate) const fn voice(index: u8) -> VoiceFrame {
        VoiceFrame {
            ambe: [index; 9],
            slow_data: [0x22; 3],
        }
    }

    pub(crate) fn frame(self, stream_id: StreamId, index: u8) -> Vec<u8> {
        self.stream(stream_id)
            .encode_frame(sequence(index), &Self::voice(index))
    }

    pub(crate) fn end(self, stream_id: StreamId, index: u8) -> Vec<u8> {
        self.stream(stream_id).encode_end(sequence(index))
    }

    /// How often the station sends the header before the first frame.
    pub(crate) const fn header_copies(self) -> usize {
        match self.protocol {
            ProtocolKind::DPlus | ProtocolKind::DExtra => 5,
            ProtocolKind::Dcs => 0,
        }
    }

    /// Packets of a transmission of `frames` frames, from the start to the end.
    pub(crate) fn transmission(self, frames: u8) -> Vec<Vec<u8>> {
        let mut packets = vec![self.start(STREAM); self.header_copies()];
        packets.extend((0..frames).map(|index| self.frame(STREAM, index)));
        packets.push(self.end(STREAM, frames));
        packets
    }

    /// What each of the other members of the module gets for a
    /// [`Self::transmission`]: the same packets, and in `DPlus` the header again
    /// after every 21st frame.
    pub(crate) fn forwarded(self, frames: u8) -> Vec<Vec<u8>> {
        let mut packets = self.transmission(frames);
        if self.protocol == ProtocolKind::DPlus {
            for index in (0..frames).filter(|index| index % 21 == 20).rev() {
                // Behind the headers and the frame of this index.
                let place = self.header_copies() + usize::from(index) + 1;
                packets.insert(place, self.start(STREAM));
            }
        }
        packets
    }
}

/// Number of the frame at `index` in its superframe.
const fn sequence(index: u8) -> FrameSequence {
    match FrameSequence::new(index % 21) {
        Some(sequence) => sequence,
        None => unreachable!(),
    }
}
