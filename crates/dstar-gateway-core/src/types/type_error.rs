//! The reasons why something is no value of a type.

/// Why a text or another value is no value of a type in [`crate::types`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TypeError {
    /// The text is not the name of a [`ProtocolKind`](super::ProtocolKind).
    #[error("reflector protocol must be DPlus, DExtra or DCS")]
    UnknownProtocol,
    /// The name of a [`DcsReflector`](super::DcsReflector) has another
    /// beginning.
    #[error("the name of a DCS reflector must begin with DCS")]
    InvalidDcsReflector,
    /// It does not fit into a [`RoutingCallsign`](super::RoutingCallsign).
    #[error("a callsign must have one to seven characters, all of them printable ASCII")]
    InvalidRoutingCallsign,
    /// The character is not the letter of a [`Module`](super::Module).
    #[error("{got:?} is no module: a module is a letter from A to Z")]
    InvalidModule {
        /// The character.
        got: char,
    },
    /// The text is not the one letter of a [`Module`](super::Module).
    #[error("a module is one letter from A to Z, not a text of {got} bytes")]
    InvalidModuleLength {
        /// Bytes in the text.
        got: usize,
    },
    /// The text is no [`Callsign`](super::Callsign).
    #[error("invalid callsign: {reason}")]
    InvalidCallsign {
        /// Why it is none.
        #[source]
        reason: TextFieldError,
    },
    /// The text is no [`Suffix`](super::Suffix).
    #[error("invalid suffix: {reason}")]
    InvalidSuffix {
        /// Why it is none.
        #[source]
        reason: TextFieldError,
    },
    /// The name of a [`ReflectorCallsign`](super::ReflectorCallsign) has another
    /// beginning.
    #[error("the name of a reflector must begin with REF, XRF, XLX or DCS")]
    InvalidReflectorCallsign,
}

/// Why a text does not fit into a field of a packet.
///
/// Spaces at the end of the text do not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum TextFieldError {
    /// There is no text, and the field needs one.
    #[error("text is empty")]
    Empty,
    /// The text is longer than the field.
    #[error("text has {got} bytes; maximum is {max}")]
    TooLong {
        /// Bytes in the text.
        got: usize,
        /// Bytes in the field.
        max: usize,
    },
    /// The text has a character that is not printable ASCII.
    #[error("byte {byte:#04X} at offset {offset} is not printable ASCII")]
    NonPrintable {
        /// Position of its first byte, counted from 0.
        offset: usize,
        /// Its first byte.
        byte: u8,
    },
}
