//! Voice streams as packets.

use crate::diagnostic::{Diagnostic, DiagnosticSink};
use crate::header::{DstarHeader, HeaderFlags};
use crate::types::{FrameSequence, ProtocolKind, StreamId};
use crate::voice::{AMBE_SILENCE, VoiceFrame};

use super::{dcs, dplus, dsvt};

/// Bit in the number of a frame that marks the last packet of its stream.
pub(super) const LAST: u8 = 0x40;

/// What the last packet of a `DPlus` or `DCS` stream has in place of slow data.
///
/// `ircDDBGateway/Common/DStarDefines.h:34` (`END_PATTERN_BYTES`) and
/// `ircDDBGateway/Common/AMBEData.cpp:410-414`.
pub(super) const END_MARK: [u8; 3] = [0x55; 3];

/// The voice in the last packet of a `DPlus` or `DCS` stream.
pub(super) const END_FRAME: VoiceFrame = VoiceFrame {
    ambe: AMBE_SILENCE,
    slow_data: END_MARK,
};

/// How often the header that opens a stream is sent. Nobody hears a stream
/// whose header got lost, and a receiver takes the copies for one header.
///
/// `ircDDBGateway/Common/DExtraProtocolHandler.cpp:64` and
/// `ircDDBGateway/Common/DPlusProtocolHandler.cpp:64`; for `DExtra` also
/// `xlxd/src/cdextraprotocol.cpp:264`.
pub const HEADER_COPIES: usize = 5;

/// Packet of a voice stream, as it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoicePacket {
    /// Header of the stream. It opens the stream and comes more than once, in
    /// case a datagram gets lost and for listeners who join later.
    Header {
        /// Number of the stream.
        stream_id: StreamId,
        /// The header.
        header: DstarHeader,
    },
    /// 20 ms of voice.
    Frame {
        /// Number of the stream.
        stream_id: StreamId,
        /// Header of the stream, which only `DCS` sends with every frame.
        header: Option<DstarHeader>,
        /// Received number of the frame. [`FrameSequence::new`] checks it.
        seq: u8,
        /// The voice and its slow data.
        frame: VoiceFrame,
    },
    /// End of the stream.
    End {
        /// Number of the stream.
        stream_id: StreamId,
        /// Received number, in which the bit `0x40` marks the end.
        seq: u8,
    },
}

impl VoicePacket {
    /// Number of the stream.
    #[must_use]
    pub const fn stream_id(&self) -> StreamId {
        match self {
            Self::Header { stream_id, .. }
            | Self::Frame { stream_id, .. }
            | Self::End { stream_id, .. } => *stream_id,
        }
    }

    /// Header of the stream, if the packet has one.
    #[must_use]
    pub const fn header(&self) -> Option<DstarHeader> {
        match self {
            Self::Header { header, .. } => Some(*header),
            Self::Frame { header, .. } => *header,
            Self::End { .. } => None,
        }
    }

    /// Reports flags and numbers that a sender should not send.
    pub(super) fn diagnose(&self, protocol: ProtocolKind, diagnostics: &mut dyn DiagnosticSink) {
        let number = match *self {
            Self::Header { .. } => None,
            Self::Frame { seq, .. } => Some(seq),
            Self::End { seq, .. } => Some(seq & !LAST),
        };
        if let Some(header) = self.header()
            && header.flags != HeaderFlags::NONE
        {
            diagnostics.record(Diagnostic::HeaderFlagsNonZero {
                protocol,
                flags: header.flags,
            });
        }
        if let Some(got) = number
            && FrameSequence::new(got).is_none()
        {
            diagnostics.record(Diagnostic::VoiceSeqOutOfRange {
                protocol,
                stream_id: self.stream_id(),
                got,
            });
        }
    }
}

/// Writes the packets of one voice stream in the form of a protocol.
///
/// ```
/// use dstar_gateway_core::codec::StreamEncoder;
/// use dstar_gateway_core::{
///     DstarHeader, FrameSequence, HeaderFlags, ProtocolKind, StreamId, Suffix, VoiceFrame,
/// };
///
/// let stream = StreamEncoder {
///     protocol: ProtocolKind::DExtra,
///     stream_id: StreamId::new(0x1234).ok_or("no stream has the number 0")?,
///     header: DstarHeader {
///         flags: HeaderFlags::NONE,
///         rpt2: "XRF000 A".parse()?,
///         rpt1: "W1AW   B".parse()?,
///         ur_call: "CQCQCQ".parse()?,
///         my_call: "W1AW".parse()?,
///         my_suffix: Suffix::EMPTY,
///     },
/// };
/// let mut packets = stream.encode_start();
/// packets.push(stream.encode_frame(FrameSequence::ZERO, &VoiceFrame::silence()));
/// packets.push(stream.encode_end(FrameSequence::ZERO.next()));
/// let lengths: Vec<usize> = packets.iter().map(Vec::len).collect();
/// assert_eq!(lengths, [56, 56, 56, 56, 56, 27, 27]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StreamEncoder {
    /// Protocol of the link that carries the stream.
    pub protocol: ProtocolKind,
    /// Number of the stream.
    pub stream_id: StreamId,
    /// Header of the stream.
    pub header: DstarHeader,
}

impl StreamEncoder {
    /// Packets that open the stream: [`HEADER_COPIES`] of the header.
    ///
    /// Empty for `DCS`, whose frames contain the header.
    #[must_use]
    pub fn encode_start(&self) -> Vec<Vec<u8>> {
        self.encode_header()
            .map_or_else(Vec::new, |header| vec![header; HEADER_COPIES])
    }

    /// The header alone, for listeners who join while the stream runs.
    ///
    /// `None` for `DCS`, whose frames contain the header. `DPlus` and `DExtra`
    /// send zeros in place of the flags.
    #[must_use]
    pub fn encode_header(&self) -> Option<Vec<u8>> {
        match self.protocol {
            ProtocolKind::DPlus => Some(dplus::header(self.stream_id, &self.header).to_vec()),
            ProtocolKind::DExtra => Some(dsvt::header(self.stream_id, &self.header).to_vec()),
            ProtocolKind::Dcs => None,
        }
    }

    /// Packet with 20 ms of voice.
    #[must_use]
    pub fn encode_frame(&self, sequence: FrameSequence, frame: &VoiceFrame) -> Vec<u8> {
        let number = sequence.get();
        match self.protocol {
            ProtocolKind::DPlus => dplus::frame(self.stream_id, number, frame).to_vec(),
            ProtocolKind::DExtra => dsvt::frame(self.stream_id, number, frame).to_vec(),
            ProtocolKind::Dcs => dcs::frame(self.stream_id, &self.header, number, frame).to_vec(),
        }
    }

    /// Packet that ends the stream. `sequence` is the number that the next frame
    /// would have had.
    #[must_use]
    pub fn encode_end(&self, sequence: FrameSequence) -> Vec<u8> {
        let number = sequence.get() | LAST;
        match self.protocol {
            ProtocolKind::DPlus => dplus::end(self.stream_id, number).to_vec(),
            ProtocolKind::DExtra => {
                dsvt::frame(self.stream_id, number, &VoiceFrame::silence()).to_vec()
            }
            ProtocolKind::Dcs => {
                dcs::frame(self.stream_id, &self.header, number, &END_FRAME).to_vec()
            }
        }
    }
}
