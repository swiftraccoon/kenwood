//! The encoded prefix of an update archive, and the start that the headers of
//! both images have in common with it.

use std::fmt;
use std::str::FromStr;

use super::{FirmwareError, array_at, version_at};
use crate::Error;

/// Length of the prefix in bytes.
pub(crate) const PREFIX_LEN: usize = 112;

/// First bytes of the decoded prefix and of both headers.
pub(crate) const MAGIC: [u8; 16] = *b"KENWOODAMRBINARY";

/// The model, which follows [`MAGIC`].
pub(crate) const MODEL: [u8; 16] = *b"TM-D750AES 2026\0";

/// The mask of the prefix of an update archive, 8 bytes.
///
/// A byte of the prefix is decoded by `reverse_bits(byte) ^ mask[offset % 8]`.
/// `Debug` hides the mask. An error names a length or the position of a digit,
/// never the text.
///
/// ```
/// use tmd750_fw::firmware::PrefixMask;
///
/// let mask: PrefixMask = "00".repeat(8).parse()?;
/// assert_eq!(format!("{mask:?}"), "PrefixMask(<redacted>)");
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PrefixMask([u8; 8]);

impl fmt::Debug for PrefixMask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PrefixMask(<redacted>)")
    }
}

impl PrefixMask {
    /// Make a mask from its bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 8]) -> Self {
        Self(bytes)
    }
}

impl FromStr for PrefixMask {
    type Err = Error;

    /// Make a mask from 16 hexadecimal digits.
    ///
    /// White space around the text and a leading `0x` or `0X` are optional.
    ///
    /// # Errors
    /// Returns [`Error::InvalidHex`] for text that is not hexadecimal and
    /// [`Error::InvalidMaskLength`] for another number of bytes.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = crate::hex::decode(text)?;
        let actual = bytes.len();
        let array = bytes
            .try_into()
            .map_err(|_| Error::InvalidMaskLength { actual })?;
        Ok(Self(array))
    }
}

/// The version and the length of one part, as a header stores them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderRecord {
    /// Version, such as `V1.02.000`, without trailing spaces and NUL bytes.
    pub version: String,
    /// Length in bytes.
    pub size: u32,
}

/// Check the start of a header, and read the three records behind it.
pub(super) fn parse_records(header: &[u8]) -> Result<[HeaderRecord; 3], FirmwareError> {
    if array_at(header, 0, "firmware header")? != MAGIC {
        return Err(FirmwareError::MagicMismatch);
    }
    let model = array_at(header, 0x10, "firmware header")?;
    if model != MODEL {
        return Err(FirmwareError::ModelMismatch {
            model: String::from_utf8_lossy(&model)
                .trim_end_matches('\0')
                .to_owned(),
        });
    }
    let record = |offset| {
        Ok(HeaderRecord {
            version: version_at(header, offset)?,
            size: array_at(header, offset + 12, "firmware header").map(u32::from_le_bytes)?,
        })
    };
    Ok([record(0x20)?, record(0x30)?, record(0x40)?])
}

/// What the prefix of an update archive says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Prefix {
    /// Versions and lengths of the release, of the encrypted panel image and of
    /// the encrypted deck image.
    pub(crate) records: [HeaderRecord; 3],
    /// AES-CBC IV of both encrypted images.
    pub(crate) iv: [u8; 16],
}

/// Decode the prefix of an update archive.
///
/// Each byte of the mask covers two bytes of [`MAGIC`], so one wrong byte is
/// enough for [`FirmwareError::PrefixMaskMismatch`].
pub(crate) fn decode_prefix(
    encoded: &[u8; PREFIX_LEN],
    mask: PrefixMask,
) -> Result<Prefix, FirmwareError> {
    let mut decoded = *encoded;
    for (byte, mask) in decoded.iter_mut().zip(mask.0.iter().cycle()) {
        *byte = byte.reverse_bits() ^ mask;
    }
    let records = parse_records(&decoded).map_err(|error| match error {
        FirmwareError::MagicMismatch => FirmwareError::PrefixMaskMismatch,
        other => other,
    })?;
    // The first of 16 reserved bytes tells that the images are not encrypted.
    if array_at(&decoded, 0x60, "prefix")? != [0] {
        return Err(FirmwareError::NotEncrypted);
    }
    let iv = array_at(&decoded, 0x50, "prefix")?;
    Ok(Prefix { records, iv })
}

/// Encode the prefix of a made-up archive.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn encode_prefix(mut decoded: [u8; PREFIX_LEN], mask: PrefixMask) -> [u8; PREFIX_LEN] {
    for (byte, mask) in decoded.iter_mut().zip(mask.0.iter().cycle()) {
        *byte = (*byte ^ mask).reverse_bits();
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    const MASK: PrefixMask =
        PrefixMask::from_bytes([0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]);
    /// The prefix of [`decoded`], encoded with [`MASK`] by another program.
    const ENCODED: &str = concat!(
        "5266d00c63279175328ee074e357f96d",
        "aa7616c47d79bf75220ea6aa9d99dff7",
        "ea58d6ea8da1bffb6cc0a6e29115b3f7",
        "ea58d6ea8da1bffbecc0a6e29195b3f7",
        "ea58d6ea8da1bffb2cc0a6e29155b3f7",
        "8541e723b470d6129551f733a460c602",
        "80c4a2e691d5b3f780c4a2e691d5b3f7",
    );

    /// A made-up prefix.
    fn decoded() -> TestResult<[u8; PREFIX_LEN]> {
        let mut prefix = [MAGIC, MODEL].concat();
        for (version, size) in [
            (b"V9.08.007   ", 0x300_u32),
            (b"V9.08.006   ", 0x200),
            (b"V9.08.005   ", 0x100),
        ] {
            prefix.extend(version);
            prefix.extend(size.to_le_bytes());
        }
        prefix.extend(0xA0..0xB0);
        prefix.extend([0; 16]);
        Ok(prefix.try_into().map_err(|_| "length of the prefix")?)
    }

    #[test]
    fn neither_debug_nor_an_error_shows_the_mask() -> TestResult {
        const TEXT: &str = "0123456789abcdef";
        assert_eq!(format!("{MASK:?}"), "PrefixMask(<redacted>)", "debug");
        for text in [TEXT.to_owned(), format!(" 0x{TEXT}\n")] {
            assert_eq!(text.parse::<PrefixMask>()?, MASK, "{text:?}");
        }
        let Err(error) = "0123456789abcdeg".parse::<PrefixMask>() else {
            return Err("a mask with the digit g was accepted".into());
        };
        let message = error.to_string();
        assert!(message.contains("position 15"), "{message}");
        assert!(
            !message.contains("0123") && !message.contains("cdeg"),
            "a part of the mask: {message}"
        );
        for length in [0, 7, 9] {
            let result = "00".repeat(length).parse::<PrefixMask>();
            assert!(
                matches!(result, Err(Error::InvalidMaskLength { actual }) if actual == length),
                "{length} bytes: {result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_prefix_of_another_program_is_decoded() -> TestResult {
        let encoded = hex::decode(ENCODED)?.try_into().map_err(|_| "length")?;
        let prefix = decode_prefix(&encoded, MASK)?;
        assert_eq!(
            prefix
                .records
                .each_ref()
                .map(|record| (record.version.as_str(), record.size)),
            [
                ("V9.08.007", 0x300),
                ("V9.08.006", 0x200),
                ("V9.08.005", 0x100)
            ],
            "records"
        );
        assert_eq!(prefix.iv.to_vec(), (0xA0..0xB0).collect::<Vec<_>>(), "IV");
        assert_eq!(encode_prefix(decoded()?, MASK), encoded, "encoded again");
        Ok(())
    }

    #[test]
    fn a_wrong_mask_and_a_wrong_field_are_different_errors() -> TestResult {
        let encoded = encode_prefix(decoded()?, MASK);
        for index in 0..8 {
            let mut mask = MASK;
            *mask.0.get_mut(index).ok_or("index")? ^= 0x80;
            assert_eq!(
                decode_prefix(&encoded, mask),
                Err(FirmwareError::PrefixMaskMismatch),
                "wrong mask byte {index}"
            );
        }
        for (label, offset, byte, expected) in [
            (
                "model",
                0x10,
                b'X',
                FirmwareError::ModelMismatch {
                    model: "XM-D750AES 2026".to_owned(),
                },
            ),
            (
                "version",
                0x32,
                0xFF,
                FirmwareError::InvalidVersion { offset: 0x30 },
            ),
            ("flag", 0x60, 1, FirmwareError::NotEncrypted),
        ] {
            let mut prefix = decoded()?;
            *prefix.get_mut(offset).ok_or("offset")? = byte;
            let result = decode_prefix(&encode_prefix(prefix, MASK), MASK);
            assert_eq!(result, Err(expected), "{label}");
        }
        Ok(())
    }
}
