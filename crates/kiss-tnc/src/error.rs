//! What can be wrong with a frame, a command or a port.

use thiserror::Error;

/// A frame, a command or a port that the KISS specification does not allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum KissError {
    /// Fewer than two bytes: no room for the [`FEND`](crate::FEND) at the start
    /// and the one at the end.
    #[error("KISS frame too short")]
    FrameTooShort,
    /// The first byte is no [`FEND`](crate::FEND).
    #[error("KISS frame missing start FEND")]
    MissingStartDelimiter,
    /// The last byte is no [`FEND`](crate::FEND).
    #[error("KISS frame missing end FEND")]
    MissingEndDelimiter,
    /// Nothing stands between the first and the last [`FEND`](crate::FEND).
    #[error("empty KISS frame (no type byte)")]
    EmptyFrame,
    /// No command has this number.
    #[error("unknown KISS command {0:#04x}")]
    UnknownCommand(u8),
    /// No port has this number; the last one is 15.
    #[error("KISS port {0} exceeds 15")]
    InvalidPort(u8),
    /// A [`FESC`](crate::FESC) stands before a byte that is neither
    /// [`TFEND`](crate::TFEND) nor [`TFESC`](crate::TFESC).
    #[error("invalid KISS escape sequence")]
    InvalidEscapeSequence,
    /// The frame ends after a [`FESC`](crate::FESC).
    #[error("truncated KISS escape sequence")]
    TruncatedEscapeSequence,
    /// A [`FEND`](crate::FEND) stands between the bytes of a single frame.
    #[error("unexpected FEND inside KISS frame body")]
    UnexpectedFrameDelimiter,
    /// The frame, or what has come of it, is longer than the
    /// [`KissDecoder`](crate::KissDecoder) accepts.
    #[error("KISS frame exceeds maximum length")]
    FrameTooLong,
}
