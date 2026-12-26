//! Why a datagram cannot be read.

use crate::types::Callsign;

/// A datagram is no packet of its protocol.
///
/// This happens on healthy links: some reflectors send ten bytes behind the end
/// of every voice stream. A session drops such a datagram and goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// No packet of the protocol has this length, or it has another type byte.
    #[error("unknown packet of {length} bytes")]
    UnknownPacket {
        /// Length of the datagram.
        length: usize,
    },

    /// The last byte of a `DPlus` packet of five bytes is neither 1, to link,
    /// nor 0, to unlink.
    #[error("unknown DPlus control byte {byte:#04x}")]
    UnknownControlByte {
        /// The byte.
        byte: u8,
    },

    /// The answer to a link request of `DExtra` or `DCS` is neither `ACK` nor
    /// `NAK`.
    #[error("unknown answer to a link request: {}", word.escape_ascii())]
    UnknownLinkReply {
        /// The three bytes in the place of the word.
        word: [u8; 3],
    },

    /// A link request or the answer to it has no module letter, or one where a
    /// space belongs.
    #[error("byte {byte:#04x} at offset {offset} is no module of a link")]
    InvalidModule {
        /// Position of the byte: 8 for the station, 9 for the reflector.
        offset: usize,
        /// The byte.
        byte: u8,
    },

    /// The station of a link request or its answer has no callsign of up to
    /// seven printable characters.
    #[error("no callsign of a station: {callsign}")]
    InvalidCallsign {
        /// The first eight bytes of the packet.
        callsign: Callsign,
    },

    /// A datagram with the length of a voice packet does not begin like one.
    #[error("voice packet begins with {got:02X?}")]
    VoiceMagicMissing {
        /// The four bytes in the place of `DSVT` or, for `DCS`, `0001`.
        got: [u8; 4],
    },

    /// The number of a voice stream is 0, which no stream has.
    #[error("voice packet of stream 0")]
    StreamIdZero,
}
