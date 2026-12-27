//! The form in which the memory stores a text.

use std::fmt;

#[cfg(test)]
#[path = "stored_text_tests.rs"]
mod tests;

/// The byte that introduces a character from U+0101 to U+01FF.
const LEAD_BYTE: u8 = 0x01;

/// A name or memo in the form in which the lists of the radio store it: up to
/// `N` bytes, filled with NUL.
///
/// ```
/// use kenwood_tmd750::memory::StoredText;
///
/// let name: StoredText<16> = "Zürich HB9".parse()?;
/// assert_eq!(name.to_string(), "Zürich HB9");
/// assert!("Zürich HB9".parse::<StoredText<8>>().is_err());
/// # Ok::<(), kenwood_tmd750::memory::StoredTextError>(())
/// ```
///
/// | Character | Stored as |
/// |---|---|
/// | U+0020 to U+00FF without the control characters | one byte, its number |
/// | U+0101 to U+01FF | `0x01` and the low byte of its number: `01 19` for `ę`, U+0119 |
///
/// Other characters cannot be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredText<const N: usize>([u8; N]);

impl<const N: usize> StoredText<N> {
    /// No text: `N` NUL bytes.
    pub const EMPTY: Self = Self([0; N]);

    /// The stored form of `text`.
    ///
    /// # Errors
    ///
    /// Returns [`StoredTextError::NotStorable`] for a character that cannot be
    /// stored, and for a text that takes more than `N` bytes.
    pub fn new(text: &str) -> Result<Self, StoredTextError> {
        let refused = || StoredTextError::NotStorable {
            text: text.to_owned(),
            capacity: N,
        };
        let mut stored = [0; N];
        let mut length = 0;
        for character in text.chars() {
            let (encoded, width) = encode(character).ok_or_else(refused)?;
            let end = length + width;
            stored
                .get_mut(length..end)
                .ok_or_else(refused)?
                .copy_from_slice(encoded.get(..width).ok_or_else(refused)?);
            length = end;
        }
        Ok(Self(stored))
    }

    /// The text that a list holds in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`StoredTextError::Malformed`] for a control character, a `0x01`
    /// without a byte after it, and anything but NUL after the first NUL.
    pub fn from_bytes(bytes: [u8; N]) -> Result<Self, StoredTextError> {
        match decode(&bytes) {
            Some(_) => Ok(Self(bytes)),
            None => Err(StoredTextError::Malformed {
                bytes: bytes.to_vec(),
            }),
        }
    }

    /// The text at the start of `bytes`, up to the first NUL or the first byte that
    /// is no character.
    pub(crate) fn start_of(mut bytes: [u8; N]) -> Self {
        for length in (0..N).rev() {
            if decode(&bytes).is_some() {
                break;
            }
            if let Some(last) = bytes.get_mut(length) {
                *last = 0;
            }
        }
        Self(bytes)
    }

    /// As much of `text` as fits, in whole characters. A NUL ends it. `None` when
    /// it has a character before its end that cannot be stored.
    pub(crate) fn cut(text: &str) -> Option<Self> {
        let mut stored = [0; N];
        let mut length = 0;
        for character in text.chars() {
            if length == N || character == '\0' {
                break;
            }
            let (encoded, width) = encode(character)?;
            let Some(place) = stored.get_mut(length..length + width) else {
                break;
            };
            place.copy_from_slice(encoded.get(..width)?);
            length += width;
        }
        Some(Self(stored))
    }

    /// The stored bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; N] {
        &self.0
    }

    /// Whether the text is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.first().is_none_or(|&byte| byte == 0)
    }
}

impl<const N: usize> fmt::Display for StoredText<N> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&decode(&self.0).unwrap_or_default())
    }
}

impl<const N: usize> Default for StoredText<N> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<const N: usize> AsRef<[u8]> for StoredText<N> {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl<const N: usize> std::str::FromStr for StoredText<N> {
    type Err = StoredTextError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl<const N: usize> TryFrom<&str> for StoredText<N> {
    type Error = StoredTextError;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<const N: usize> TryFrom<[u8; N]> for StoredText<N> {
    type Error = StoredTextError;
    fn try_from(value: [u8; N]) -> Result<Self, Self::Error> {
        Self::from_bytes(value)
    }
}

impl<const N: usize> From<StoredText<N>> for [u8; N] {
    fn from(value: StoredText<N>) -> Self {
        value.0
    }
}

/// Why a text cannot be stored, or why stored bytes are no text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StoredTextError {
    /// The text has a character that cannot be stored, or is too long.
    #[error("{text:?} has no stored form of at most {capacity} bytes")]
    NotStorable {
        /// The text.
        text: String,
        /// How many bytes it can take.
        capacity: usize,
    },
    /// The bytes are no text that is filled with NUL.
    #[error("stored text {bytes:02X?} is not text followed by NUL padding")]
    Malformed {
        /// The bytes.
        bytes: Vec<u8>,
    },
}

/// The stored bytes of a character, and how many of the two are used.
fn encode(character: char) -> Option<([u8; 2], usize)> {
    let code = u32::from(character);
    let [low, high, ..] = code.to_le_bytes();
    if character.is_control() || code > 0x1FF || code == 0x100 {
        None
    } else if high == 0 {
        Some(([low, 0], 1))
    } else {
        Some(([LEAD_BYTE, low], 2))
    }
}

/// The stored bytes of `text` without padding, or `None` if it has a character
/// that cannot be stored.
pub(crate) fn encode_text(text: &str) -> Option<Vec<u8>> {
    let mut stored = Vec::with_capacity(text.len());
    for character in text.chars() {
        let (encoded, width) = encode(character)?;
        stored.extend(encoded.into_iter().take(width));
    }
    Some(stored)
}

/// The text in stored bytes up to the first NUL, whatever follows that, or
/// `None` if they are none.
pub(crate) fn decode_start(bytes: &[u8]) -> Option<String> {
    bytes.split(|&byte| byte == 0).next().and_then(decode)
}

/// The text in stored bytes, or `None` if they are none.
fn decode(bytes: &[u8]) -> Option<String> {
    let mut text = String::new();
    let mut rest = bytes;
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == 0 {
            return tail.iter().all(|&padding| padding == 0).then_some(text);
        }
        let (character, after) = decode_character(byte, tail);
        text.push(character?);
        rest = after;
    }
    Some(text)
}

/// The text in stored bytes up to the first NUL, with U+FFFD for what is no
/// character.
pub(crate) fn decode_lossy(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut rest = bytes;
    while let Some((&byte, tail)) = rest.split_first()
        && byte != 0
    {
        let (character, after) = decode_character(byte, tail);
        text.push(character.unwrap_or(char::REPLACEMENT_CHARACTER));
        rest = after;
    }
    text
}

/// The character that begins with `byte` and goes on in `tail`, or `None` if it
/// is none, and what follows it.
fn decode_character(byte: u8, tail: &[u8]) -> (Option<char>, &[u8]) {
    if byte != LEAD_BYTE {
        let character = char::from(byte);
        return ((!character.is_control()).then_some(character), tail);
    }
    match tail.split_first() {
        Some((&low, after)) if low != 0 => (char::from_u32(0x100 | u32::from(low)), after),
        _ => (None, tail),
    }
}
