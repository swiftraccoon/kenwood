// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! WAV files with the decoded audio: one channel, 8000 samples per second and
//! 16 bits per sample.

/// Samples per second that the AMBE decoder gives.
const SAMPLE_RATE: u32 = 8000;

/// Why samples do not become a WAV file.
#[derive(Debug, thiserror::Error)]
pub enum WavError {
    /// There are more than the 2,147,483,629 samples, about 74 hours, that the
    /// format can hold, or more than this system can address.
    #[error("{samples} samples do not fit into a WAV file")]
    TooLong {
        /// How many samples there are.
        samples: usize,
    },
    /// There is not enough memory.
    #[error("no memory for the WAV file: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
}

/// The bytes of a WAV file with these samples.
///
/// ```
/// let file = stargazer::wav::encode(&[0; 160])?;
/// assert_eq!(file.len(), 44 + 2 * 160, "a header and two bytes per sample");
/// assert!(file.starts_with(b"RIFF"));
/// # Ok::<(), stargazer::wav::WavError>(())
/// ```
///
/// # Errors
///
/// Returns a [`WavError`] for more samples than a file or the memory can hold.
pub fn encode(samples: &[i16]) -> Result<Vec<u8>, WavError> {
    let WavSizes {
        data_len,
        riff_len,
        total,
    } = sizes(samples.len())?;
    let mut file = Vec::new();
    file.try_reserve_exact(total)
        .map_err(WavError::Allocation)?;
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&riff_len.to_le_bytes());
    file.extend_from_slice(b"WAVE");
    file.extend_from_slice(b"fmt ");
    file.extend_from_slice(&16u32.to_le_bytes()); // bytes of the format that follow
    file.extend_from_slice(&1u16.to_le_bytes()); // plain samples
    file.extend_from_slice(&1u16.to_le_bytes()); // channels
    file.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    file.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // bytes per second
    file.extend_from_slice(&2u16.to_le_bytes()); // bytes per sample
    file.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        file.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(file)
}

struct WavSizes {
    data_len: u32,
    riff_len: u32,
    total: usize,
}

fn sizes(samples: usize) -> Result<WavSizes, WavError> {
    let too_long = || WavError::TooLong { samples };
    let data_len = samples
        .checked_mul(2)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .ok_or_else(too_long)?;
    let riff_len = data_len.checked_add(36).ok_or_else(too_long)?;
    let total = usize::try_from(data_len)
        .ok()
        .and_then(|bytes| bytes.checked_add(44))
        .ok_or_else(too_long)?;
    Ok(WavSizes {
        data_len,
        riff_len,
        total,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn le16(bytes: &[u8], at: usize) -> Result<u16, Box<dyn std::error::Error>> {
        Ok(u16::from_le_bytes(
            bytes.get(at..at + 2).ok_or("short u16")?.try_into()?,
        ))
    }

    fn le32(bytes: &[u8], at: usize) -> Result<u32, Box<dyn std::error::Error>> {
        Ok(u32::from_le_bytes(
            bytes.get(at..at + 4).ok_or("short u32")?.try_into()?,
        ))
    }

    #[test]
    fn header_is_canonical_for_known_length() -> TestResult {
        let bytes = encode(&[0i16; 160])?;
        assert_eq!(bytes.len(), 44 + 320);
        assert_eq!(bytes.get(..4).ok_or("riff")?, b"RIFF");
        assert_eq!(bytes.get(8..12).ok_or("wave")?, b"WAVE");
        assert_eq!(bytes.get(12..16).ok_or("fmt")?, b"fmt ");
        assert_eq!(bytes.get(36..40).ok_or("data")?, b"data");
        // riff size = 36 + data
        assert_eq!(le32(&bytes, 4)?, 36 + 320);
        // PCM format tag 1, mono, 8000 Hz, byte rate 16000, block align 2, 16 bits
        assert_eq!(le16(&bytes, 20)?, 1);
        assert_eq!(le16(&bytes, 22)?, 1);
        assert_eq!(le32(&bytes, 24)?, 8000);
        assert_eq!(le32(&bytes, 28)?, 16_000);
        assert_eq!(le16(&bytes, 32)?, 2);
        assert_eq!(le16(&bytes, 34)?, 16);
        assert_eq!(le32(&bytes, 40)?, 320);
        Ok(())
    }

    #[test]
    fn samples_are_little_endian_in_order() -> TestResult {
        let bytes = encode(&[1i16, -2])?;
        assert_eq!(bytes.get(44..).ok_or("samples")?, &[0x01, 0x00, 0xFE, 0xFF]);
        Ok(())
    }

    #[test]
    fn riff_size_boundaries_reject_instead_of_saturating() -> TestResult {
        let maximum = usize::try_from((u32::MAX - 36) / 2)?;
        let WavSizes {
            data_len: data,
            riff_len: riff,
            total,
        } = sizes(maximum)?;
        assert_eq!(data, 4_294_967_258);
        assert_eq!(riff, 4_294_967_294);
        assert_eq!(total, maximum * 2 + 44);
        assert!(matches!(sizes(maximum + 1), Err(WavError::TooLong { .. })));
        assert!(sizes(usize::MAX).is_err());
        Ok(())
    }
}
