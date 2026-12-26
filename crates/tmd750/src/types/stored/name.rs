//! The names of channels and memory groups.

use std::fmt;
use std::str::FromStr;

use crate::memory::{StoredText, StoredTextError, decode_lossy};

#[cfg(test)]
#[path = "name_tests.rs"]
mod tests;

/// How many bytes the name of a channel has.
pub const CHANNEL_NAME_SIZE: usize = 16;

/// The name of a channel or of a memory group.
///
/// ```
/// use kenwood_tmd750::types::ChannelName;
///
/// let name: ChannelName = "Club repeater".parse()?;
/// assert_eq!(name.text(), "Club repeater");
/// assert!("a name that is too long".parse::<ChannelName>().is_err());
/// assert!(ChannelName::EMPTY.is_empty());
/// # Ok::<(), kenwood_tmd750::memory::StoredTextError>(())
/// ```
///
/// A name takes up to 16 bytes, in the form of a [`StoredText`]: one byte for
/// each character up to U+00FF, such as `ü`, and two for one up to U+01FF. What
/// a radio of type `K` shows for a letter outside ASCII was not tried.
///
/// A name that was read keeps its bytes, also when they are no such text.
///
/// The command `ME` keeps the name of a channel that it stores, and erases that
/// of one that it clears. No command reads or changes a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelName([u8; CHANNEL_NAME_SIZE]);

impl ChannelName {
    /// No name.
    pub const EMPTY: Self = Self([0; CHANNEL_NAME_SIZE]);

    /// The name with this text. An empty text is [`Self::EMPTY`].
    ///
    /// # Errors
    ///
    /// Returns [`StoredTextError::NotStorable`] for a text that takes more than 16
    /// bytes, or has a character that cannot be stored.
    pub fn new(text: &str) -> Result<Self, StoredTextError> {
        StoredText::new(text).map(Self::from)
    }

    /// The name with these stored bytes, whatever they are.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; CHANNEL_NAME_SIZE]) -> Self {
        Self(bytes)
    }

    /// The stored bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; CHANNEL_NAME_SIZE] {
        &self.0
    }

    /// The text up to the first zero, with U+FFFD for what is no character. It is
    /// empty for a channel without a name.
    #[must_use]
    pub fn text(&self) -> String {
        if self.is_empty() {
            String::new()
        } else {
            decode_lossy(&self.0)
        }
    }

    /// Whether there is no name: the first byte is zero, or all are `0xFF` because
    /// nothing was ever stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.first() == Some(&0) || self.0 == [0xFF; CHANNEL_NAME_SIZE]
    }
}

impl fmt::Display for ChannelName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text())
    }
}

impl Default for ChannelName {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl FromStr for ChannelName {
    type Err = StoredTextError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

impl TryFrom<&str> for ChannelName {
    type Error = StoredTextError;
    fn try_from(text: &str) -> Result<Self, Self::Error> {
        Self::new(text)
    }
}

impl From<StoredText<CHANNEL_NAME_SIZE>> for ChannelName {
    fn from(text: StoredText<CHANNEL_NAME_SIZE>) -> Self {
        Self(text.into())
    }
}
