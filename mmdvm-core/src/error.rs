//! The error of all operations of the crate.

use thiserror::Error;

/// Why bytes are no frame or no reply, or why a frame cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum MmdvmError {
    /// The first byte is not `0xE0`.
    #[error("invalid start byte: 0x{got:02X} (expected 0xE0)")]
    InvalidStartByte {
        /// The first byte.
        got: u8,
    },
    /// The length of a frame is 1 or 2, but the shortest frame has 3 bytes.
    #[error("invalid length field: {len} (minimum 3)")]
    InvalidLength {
        /// The length in the frame.
        len: u8,
    },
    /// A payload is longer than [`MAX_PAYLOAD_LEN`](crate::MAX_PAYLOAD_LEN).
    #[error("MMDVM payload too large: {len} bytes (maximum 506)")]
    PayloadTooLarge {
        /// Length of the payload in bytes.
        len: usize,
    },
    /// A status is too short.
    #[error("status response too short: {len} bytes (need at least {min})")]
    InvalidStatusLength {
        /// Length of the payload in bytes.
        len: usize,
        /// The shortest length for this version of the protocol.
        min: usize,
    },
    /// A version reply is empty or ends before the description.
    #[error("unexpected version response payload")]
    InvalidVersionResponse,
    /// The version of the protocol is neither 1 nor 2.
    #[error("unsupported MMDVM protocol version: {protocol}")]
    UnsupportedProtocolVersion {
        /// The version in the reply.
        protocol: u8,
    },
    /// The description of a modem is not UTF-8.
    #[error("invalid UTF-8 in version description at byte {valid_up_to}")]
    InvalidVersionText {
        /// How many bytes of the description are valid before the error.
        valid_up_to: usize,
        /// Length of the invalid bytes, or `None` if the description ends within
        /// a character.
        error_len: Option<usize>,
    },
    /// The description of a modem has a control character, and not only at its
    /// end.
    #[error("control character {character:?} in version description at byte {byte_offset}")]
    VersionDescriptionControl {
        /// Position of the character in the description, in bytes.
        byte_offset: usize,
        /// The character.
        character: char,
    },
    /// A byte is no [`ModemMode`](crate::ModemMode).
    #[error("unknown MMDVM modem mode: 0x{mode:02X}")]
    InvalidModemMode {
        /// The byte.
        mode: u8,
    },
}
