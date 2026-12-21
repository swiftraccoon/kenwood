//! The key of a 1.03 release.

use std::fmt;
use std::io::Write;
use std::ops::Range;
use std::str::FromStr;

use crate::firmware::decrypt_blocks;
#[cfg(any(test, feature = "testing"))]
use crate::firmware::encrypt;
use crate::{Error, Result};

/// Blocks of 16 bytes that are decrypted at once: 1 MiB.
const CHUNK_BLOCKS: usize = 1 << 16;

/// The AES-256 key of a 1.03 release, 32 bytes.
///
/// `Debug` hides the bytes. An error names a length or the position of a digit,
/// never the text.
///
/// ```
/// use tmd750_fw::release::FirmwareKey;
///
/// let key: FirmwareKey = "00".repeat(32).parse()?;
/// assert_eq!(format!("{key:?}"), "FirmwareKey(<redacted>)");
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FirmwareKey([u8; 32]);

impl fmt::Debug for FirmwareKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FirmwareKey(<redacted>)")
    }
}

impl FirmwareKey {
    /// Make a key from its bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Decrypt a part of AES-256-CBC data to a writer, 1 MiB at a time, and
    /// return how many bytes there were.
    ///
    /// `range` counts bytes of the plaintext, and the padding is a part of it.
    /// Where `ciphertext` ends before the range does, so does the output.
    pub(super) fn decrypt(
        &self,
        iv: &[u8; 16],
        ciphertext: &[u8],
        range: Range<usize>,
        mut writer: impl Write,
    ) -> Result<usize> {
        let (blocks, _) = ciphertext.as_chunks::<16>();
        let first = range.start / 16;
        let end = range.end.div_ceil(16).min(blocks.len());
        // The block before the first one takes the place of the IV.
        let mut previous = first
            .checked_sub(1)
            .and_then(|index| blocks.get(index))
            .unwrap_or(iv);
        let mut skip = range.start % 16;
        let mut left = range.len();
        for chunk in blocks
            .get(first..end)
            .unwrap_or_default()
            .chunks(CHUNK_BLOCKS)
        {
            let plaintext = decrypt_blocks(&self.0, previous, chunk);
            let wanted = plaintext.get(skip..).unwrap_or_default();
            let wanted = wanted.get(..left).unwrap_or(wanted);
            writer.write_all(wanted)?;
            left -= wanted.len();
            skip = 0;
            previous = chunk.last().unwrap_or(previous);
        }
        Ok(range.len() - left)
    }

    /// Encrypt an image for a made-up archive.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn encrypt(&self, iv: &[u8; 16], image: &[u8]) -> Vec<u8> {
        encrypt(&self.0, iv, image)
    }
}

impl FromStr for FirmwareKey {
    type Err = Error;

    /// Make a key from 64 hexadecimal digits.
    ///
    /// White space around the text and a leading `0x` or `0X` are optional.
    ///
    /// # Errors
    /// Returns [`Error::InvalidHex`] for text that is not hexadecimal and
    /// [`Error::InvalidKeyLength`] for another number of bytes.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = crate::hex::decode(text)?;
        let actual = bytes.len();
        let array = bytes
            .try_into()
            .map_err(|_| Error::InvalidKeyLength { actual })?;
        Ok(Self(array))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const IV: [u8; 16] = *b"\x20\x21\x22\x23\x24\x25\x26\x27\x28\x29\x2a\x2b\x2c\x2d\x2e\x2f";

    #[test]
    fn neither_debug_nor_an_error_shows_the_key() -> TestResult {
        let mut byte = 0..32;
        let key = FirmwareKey::from_bytes([(); 32].map(|()| byte.next().unwrap_or_default()));
        assert_eq!(format!("{key:?}"), "FirmwareKey(<redacted>)", "debug");
        for text in [
            KEY_HEX.to_owned(),
            KEY_HEX.to_uppercase(),
            format!(" 0x{KEY_HEX}\n"),
        ] {
            assert_eq!(text.parse::<FirmwareKey>()?, key, "{text:?}");
        }

        let bad_digit = format!("{}g", KEY_HEX.get(..63).ok_or("digits")?);
        let Err(error) = bad_digit.parse::<FirmwareKey>() else {
            return Err("a key with the digit g was accepted".into());
        };
        let message = error.to_string();
        assert!(message.contains("position 63"), "{message}");
        assert!(
            !message.contains("0001") && !message.contains("1e1"),
            "a part of the key: {message}"
        );
        for length in [0, 31, 33] {
            let result = "00".repeat(length).parse::<FirmwareKey>();
            assert!(
                matches!(result, Err(Error::InvalidKeyLength { actual }) if actual == length),
                "{length} bytes: {result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_ciphertext_of_openssl_is_decrypted() -> TestResult {
        let ciphertext =
            hex::decode("a6297627e85068742d1a5135889852c95d1438943288414c0fd0aa556a67d235")?;
        let mut plaintext = Vec::new();
        let key: FirmwareKey = KEY_HEX.parse()?;
        let length = key.decrypt(&IV, &ciphertext, 0..32, &mut plaintext)?;
        assert_eq!(length, 32, "length");
        assert_eq!(
            plaintext, b"TM-D750 firmware test plaintext\x01",
            "text and padding"
        );
        Ok(())
    }

    #[test]
    fn any_part_is_decrypted_without_the_rest() -> TestResult {
        let key: FirmwareKey = KEY_HEX.parse()?;
        let chunk = CHUNK_BLOCKS * 16;
        let plaintext: Vec<u8> = (0..=250_u8).cycle().take(chunk + 40).collect();
        let ciphertext = key.encrypt(&IV, &plaintext);
        for range in [
            0..0,
            0..1,
            5..16,
            15..17,
            16..48,
            30..100,
            chunk + 16..chunk + 40,
            // Longer than what is decrypted at once.
            5..chunk + 40,
        ] {
            let mut part = Vec::new();
            let length = key.decrypt(&IV, &ciphertext, range.clone(), &mut part)?;
            assert_eq!(length, range.len(), "{range:?}: length");
            assert_eq!(
                Some(part.as_slice()),
                plaintext.get(range.clone()),
                "{range:?}"
            );
        }
        let mut end = Vec::new();
        assert_eq!(
            key.decrypt(&IV, &ciphertext, chunk + 39..chunk + 100, &mut end)?,
            9,
            "up to the end of the padding"
        );
        assert_eq!(end.get(1..), Some([8; 8].as_slice()), "padding");
        assert_eq!(
            key.decrypt(&IV, &ciphertext, chunk + 100..chunk + 120, &mut end)?,
            0,
            "after the end"
        );
        let full = key.decrypt(&IV, &ciphertext, 0..32, [0; 20].as_mut_slice());
        assert!(matches!(full, Err(Error::Stream(_))), "{full:?}");
        Ok(())
    }
}
