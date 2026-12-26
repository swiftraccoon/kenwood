//! The error of frames, addresses and their parts.

use alloc::string::String;

use thiserror::Error;

/// Why bytes are not an AX.25 frame, or why values cannot be part of one.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Ax25Error {
    /// A frame has fewer than 15 bytes, the length of two addresses and a
    /// control byte.
    #[error("AX.25 packet too short")]
    PacketTooShort,
    /// A frame ends within the address of a digipeater, which has seven bytes.
    #[error("AX.25 repeater address is shorter than seven octets")]
    InvalidAddressLength,
    /// The bit that ends the addresses, bit 0, is set in a byte of a callsign
    /// or in the SSID byte of the destination.
    #[error("AX.25 address-extension bit precedes the final address octet")]
    InvalidAddressExtension,
    /// The text behind the `-` of an address is no SSID, for example `0`, `07`
    /// or `A`. The string says why.
    #[error("invalid AX.25 address: {0}")]
    InvalidAddress(String),
    /// A frame ends behind its addresses, without a control byte.
    #[error("AX.25 missing a required control field after the address block")]
    MissingControlFields,
    /// A protocol identifier was given to a frame that is neither I nor UI.
    #[error("AX.25 control byte {control:#04x} does not permit a protocol identifier")]
    UnexpectedProtocolIdentifier {
        /// The control byte of the frame.
        control: u8,
    },
    /// An I or UI frame has no protocol identifier.
    #[error("AX.25 control byte {control:#04x} requires a protocol identifier")]
    MissingProtocolIdentifier {
        /// The control byte of the frame.
        control: u8,
    },
    /// The byte `0xFF` of a protocol identifier has no second byte behind it.
    #[error("AX.25 escaped protocol identifier is missing its required extension octet")]
    MissingProtocolIdentifierExtension,
    /// A frame that cannot have information has some.
    #[error(
        "AX.25 control byte {control:#04x} does not permit an information field ({length} bytes supplied)"
    )]
    UnexpectedInformationField {
        /// The control byte of the frame.
        control: u8,
        /// The number of information bytes.
        length: usize,
    },
    /// A path has more than [`MAX_DIGIPEATERS`](crate::MAX_DIGIPEATERS)
    /// digipeaters.
    #[error("AX.25 path has more than eight digipeater addresses")]
    TooManyDigipeaters,
    /// An entry was to be inserted behind the end of a path.
    #[error("AX.25 digipeater insertion index {index} exceeds path length {len}")]
    DigipeaterIndexOutOfBounds {
        /// Where the entry was to be inserted.
        index: usize,
        /// The number of entries in the path.
        len: usize,
    },
    /// A callsign in a frame has a character that is no letter, digit or space,
    /// or a character behind the spaces that fill it up.
    #[error("AX.25 callsign contains invalid or misplaced character {0:#04x}")]
    InvalidCallsignByte(u8),
    /// A sequence number is above 7.
    #[error("invalid AX.25 modulo-8 sequence number: {0}")]
    InvalidSequenceNumber(u8),
    /// A control byte cannot be an
    /// [`UnknownUnnumberedKind`](crate::UnknownUnnumberedKind).
    #[error("invalid unknown AX.25 unnumbered control pattern: {0:#04x}")]
    InvalidUnknownUnnumberedKind(u8),
    /// A callsign is empty, has more than six characters, or has another
    /// character than `A` to `Z` and `0` to `9`. The string says which.
    #[error("invalid callsign: {0}")]
    InvalidCallsign(String),
    /// An SSID is above 15.
    #[error("invalid SSID: {0}")]
    InvalidSsid(u8),
}
