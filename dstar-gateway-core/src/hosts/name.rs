//! The names in lists of reflectors.

use checked_newtype::checked_text_traits;

/// The name of a reflector in a list, such as `REF030`.
///
/// It has one or more characters of printable ASCII, but no space and no `#`.
/// Small letters become capitals.
///
/// Do not use it as the name of a file: it can hold `/` and `..`.
///
/// ```
/// use dstar_gateway_core::hosts::HostName;
///
/// let name: HostName = "ref030".parse()?;
/// assert_eq!(name.as_str(), "REF030");
/// # Ok::<(), dstar_gateway_core::hosts::HostNameError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostName(String);

impl HostName {
    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`HostNameError::Empty`] for no text, and [`HostNameError::InvalidByte`]
    /// for the first character that a name cannot have.
    pub fn new(value: &str) -> Result<Self, HostNameError> {
        if value.is_empty() {
            return Err(HostNameError::Empty);
        }
        if let Some((index, byte)) = value
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_graphic() || *byte == b'#')
        {
            return Err(HostNameError::InvalidByte { index, byte });
        }
        Ok(Self(value.to_ascii_uppercase()))
    }

    /// The name in capitals.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_text_traits!(HostName, HostNameError);

/// Why a text is no [`HostName`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostNameError {
    /// There is no text.
    #[error("host name is empty")]
    Empty,
    /// The text has a space, a `#` or a character that is not printable ASCII.
    #[error("byte {byte:#04X} at offset {index} cannot stand in a host name")]
    InvalidByte {
        /// Position of its first byte, counted from 0.
        index: usize,
        /// Its first byte.
        byte: u8,
    },
}
