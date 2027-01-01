//! Voice packets that begin with `DSVT`: those of `DExtra`, and those of
//! `DPlus` behind two more bytes.
//!
//! | Bytes | Content |
//! |-------|---------|
//! | 0..4 | `DSVT` |
//! | 4 | `0x10` header, `0x20` voice |
//! | 5..12 | `00 00 00 20 00 01 02` |
//! | 12..14 | number of the stream, low byte first |
//! | 14 | number of the frame, `0x80` for a header |
//! | 15.. | header with its CRC (41), or voice (9) and slow data (3) |
//!
//! `ircDDBGateway/Common/HeaderData.cpp:590-635` and
//! `ircDDBGateway/Common/AMBEData.cpp:317-345`.

use crate::bytes::joined;
use crate::header::{DstarHeader, ENCODED_LEN, HeaderFlags};
use crate::types::{ProtocolKind, StreamId};
use crate::voice::VoiceFrame;

use super::reader::Reader;
use super::voice::LAST;
use super::{DecodeError, VoicePacket};

const MAGIC: [u8; 4] = *b"DSVT";
const HEADER: u8 = 0x10;
const VOICE: u8 = 0x20;

/// Length of the voice and slow data in a packet.
const FRAME_LEN: usize = 12;

/// Length of the same in the last packet of a `DPlus` stream.
const DPLUS_END_LEN: usize = 15;

/// The first 15 bytes of a packet.
const fn start(kind: u8, stream_id: StreamId, number: u8) -> [u8; 15] {
    joined(&[
        &MAGIC,
        &[kind, 0, 0, 0, 0x20, 0, 1, 2],
        &stream_id.get().to_le_bytes(),
        &[number],
    ])
}

/// The packet with a header. It has zeros in place of the flags.
pub(super) fn header(stream_id: StreamId, header: &DstarHeader) -> [u8; 56] {
    let header = header.with_flags(HeaderFlags::NONE).encode();
    joined(&[&start(HEADER, stream_id, 0x80), &header])
}

pub(super) const fn frame(stream_id: StreamId, number: u8, frame: &VoiceFrame) -> [u8; 27] {
    joined(&[&start(VOICE, stream_id, number), &frame.to_bytes()])
}

/// Reads a packet from `DSVT` on.
///
/// In `DExtra`, the bit `0x40` of its number tells the last packet of a stream.
/// In `DPlus`, its length does.
pub(super) fn decode(
    protocol: ProtocolKind,
    mut fields: Reader<'_>,
) -> Result<VoicePacket, DecodeError> {
    let got = fields.take()?;
    if got != MAGIC {
        return Err(DecodeError::VoiceMagicMissing { got });
    }
    let [kind, ..]: [u8; 8] = fields.take()?;
    let stream_id = fields.take_stream_id()?;
    let [seq] = fields.take()?;
    match (kind, fields.left()) {
        (HEADER, ENCODED_LEN) => Ok(VoicePacket::Header {
            stream_id,
            header: DstarHeader::decode(&fields.take()?),
        }),
        (VOICE, FRAME_LEN) if protocol == ProtocolKind::DPlus || seq & LAST == 0 => {
            Ok(VoicePacket::Frame {
                stream_id,
                header: None,
                seq,
                frame: fields.take_frame()?,
            })
        }
        (VOICE, FRAME_LEN | DPLUS_END_LEN) => Ok(VoicePacket::End { stream_id, seq }),
        _ => Err(fields.unknown()),
    }
}
