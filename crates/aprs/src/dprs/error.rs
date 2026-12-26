//! Why a D-PRS sentence or one of its parts is refused.

use thiserror::Error;

/// Why a line of text is no D-PRS sentence.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum DprsError {
    /// The text does not begin with `$$CRC`.
    #[error("a D-PRS sentence begins with $$CRC")]
    MissingPrefix,
    /// The sentence is longer than [`MAX_SENTENCE_BYTES`].
    ///
    /// [`MAX_SENTENCE_BYTES`]: super::MAX_SENTENCE_BYTES
    #[error("the D-PRS sentence has {got} bytes with its carriage return, at most {maximum} fit")]
    TooLong {
        /// Bytes of the sentence, with one byte for its carriage return.
        got: usize,
        /// The most bytes that a sentence can have.
        maximum: usize,
    },
    /// Four hexadecimal digits and a comma do not follow `$$CRC`.
    #[error("the D-PRS checksum is not four hexadecimal digits and a comma")]
    MalformedCrc,
    /// The sentence gives another checksum than the one that it carries.
    #[error("the D-PRS sentence carries checksum {on_wire:04X} and gives {computed:04X}")]
    CrcMismatch {
        /// The checksum of the text.
        computed: u16,
        /// The checksum in the text.
        on_wire: u16,
    },
    /// `SOURCE>ROUTE:` is not complete, or the route has other characters than
    /// letters, digits, `-`, `*` and the commas between its parts.
    #[error("the D-PRS sentence has no header SOURCE>ROUTE:")]
    MalformedHeader,
    /// The source has no permitted form.
    #[error("invalid D-PRS source")]
    InvalidSource(#[from] DprsSourceError),
}

/// Why a text is no [`DprsSource`](super::DprsSource).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum DprsSourceError {
    /// The callsign is empty or too long.
    #[error("the callsign has {got} characters, 1 to {maximum} fit")]
    CallsignLength {
        /// Characters in front of the `-`, or in the whole text without one.
        got: usize,
        /// 6 in front of a `-`, 8 without one.
        maximum: usize,
    },
    /// The callsign has another character than an ASCII letter or digit.
    #[error("{character:?} at index {index} cannot stand in a callsign")]
    CallsignCharacter {
        /// Zero-based byte index of the character.
        index: usize,
        /// The character.
        character: char,
    },
    /// The text behind the `-` is neither one letter nor an SSID.
    #[error("one letter or a number from 0 to 15 has to follow the '-' of a callsign")]
    Suffix,
}
