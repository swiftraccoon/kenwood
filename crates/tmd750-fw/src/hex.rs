//! Bytes as hexadecimal text.
//!
//! ```
//! use tmd750_fw::hex;
//!
//! assert_eq!(hex::encode(&[0x0F, 0xA5]), "0fa5");
//! assert_eq!(hex::decode("0x0FA5")?, [0x0F, 0xA5]);
//! # Ok::<(), hex::HexError>(())
//! ```

/// A text that does not stand for bytes.
///
/// The error says where the text is wrong and never shows it, because it can be
/// a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HexError {
    /// The last byte has only one digit.
    #[error("odd number of digits: {count}")]
    OddLength {
        /// The number of digits.
        count: usize,
    },
    /// A character is no hexadecimal digit.
    #[error("no digit at position {position}")]
    InvalidDigit {
        /// The number of bytes before the character, without the white space
        /// around the text and without the prefix.
        position: usize,
    },
}

/// Write bytes with two lowercase digits for each.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 0xF]);
    digits
        .filter_map(|digit| char::from_digit(digit.into(), 16))
        .collect()
}

/// Read bytes from two digits for each, in upper or lower case.
///
/// White space around the text and a leading `0x` or `0X` are optional. A text
/// without digits stands for no bytes.
///
/// # Errors
/// Returns [`HexError::InvalidDigit`] for the first character that is no digit
/// and [`HexError::OddLength`] for an odd number of digits.
pub fn decode(text: &str) -> Result<Vec<u8>, HexError> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    let digits = digits.char_indices().map(|(position, digit)| {
        let digit = digit.to_digit(16).and_then(|digit| digit.try_into().ok());
        digit.ok_or(HexError::InvalidDigit { position })
    });
    let digits: Vec<u8> = digits.collect::<Result<_, _>>()?;
    let (pairs, rest) = digits.as_chunks::<2>();
    if rest.is_empty() {
        Ok(pairs.iter().map(|[high, low]| high << 4 | low).collect())
    } else {
        let count = digits.len();
        Err(HexError::OddLength { count })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_have_two_digits() {
        let bytes = [0x00, 0x0F, 0xA5, 0xFF];
        assert_eq!(encode(&bytes), "000fa5ff", "written bytes");
        for text in ["000fa5ff", "0x000FA5FF", " 0X000fa5FF\n"] {
            assert_eq!(decode(text).as_deref(), Ok(bytes.as_slice()), "{text:?}");
        }
        for text in ["", " ", "0x"] {
            assert_eq!(decode(text), Ok(Vec::new()), "no bytes in {text:?}");
        }
    }

    #[test]
    fn an_error_has_a_position_and_no_text() {
        for (text, expected) in [
            ("abc", "odd number of digits: 3"),
            ("000fa5fg", "no digit at position 7"),
            ("0x+f", "no digit at position 0"),
            ("0é", "no digit at position 1"),
            ("0 0", "no digit at position 1"),
        ] {
            let error = decode(text).err().map(|error| error.to_string());
            assert_eq!(error.as_deref(), Some(expected), "error of {text:?}");
        }
    }
}
