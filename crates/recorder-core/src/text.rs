use std::fmt::Write as _;

use chrono::{DateTime, SecondsFormat, Utc};

/// A text as part of a file name, for example the station of a recording.
///
/// Letters, in upper case, and digits stay. Blanks around the text go, and each
/// other character becomes `-`. A text without a letter or digit becomes
/// `UNKNOWN`. Only the letters of ASCII count.
///
/// ```
/// use recorder_core::file_name_part;
///
/// assert_eq!(file_name_part("w1aw/p  "), "W1AW-P");
/// assert_eq!(file_name_part("../"), "UNKNOWN");
/// ```
#[must_use]
pub fn file_name_part(text: &str) -> String {
    let part: String = text
        .trim()
        .chars()
        .map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' => character.to_ascii_uppercase(),
            _ => '-',
        })
        .collect();
    if part.chars().all(|character| character == '-') {
        "UNKNOWN".to_owned()
    } else {
        part
    }
}

/// Bytes as two lowercase hexadecimal digits each, without separators.
///
/// ```
/// assert_eq!(recorder_core::hex_lower(&[0x0A, 0xFF]), "0aff");
/// ```
#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().fold(
        String::with_capacity(bytes.len() * 2),
        |mut digits, byte| {
            // Writing to a string does not fail.
            let _written = write!(digits, "{byte:02x}");
            digits
        },
    )
}

/// A time as in the metadata: RFC 3339 in UTC with milliseconds, for example
/// `2026-01-02T03:04:05.678Z`.
///
/// Digits after the milliseconds are cut off, not rounded.
#[must_use]
pub fn utc_millis(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    #[test]
    fn a_file_name_part_has_only_letters_digits_and_dashes() {
        for (text, part) in [
            ("W1AW", "W1AW"),
            ("BM-US", "BM-US"),
            ("w1aw/p", "W1AW-P"),
            ("  W1AW  ", "W1AW"),
            ("bm / us", "BM---US"),
            ("DÖ1ABC", "D-1ABC"),
            ("..\\..", "UNKNOWN"),
            ("../", "UNKNOWN"),
            ("   ", "UNKNOWN"),
            ("", "UNKNOWN"),
        ] {
            assert_eq!(file_name_part(text), part, "{text:?}");
        }
    }

    #[test]
    fn every_byte_gets_two_digits() {
        assert_eq!(hex_lower(&[]), "", "nothing");
        assert_eq!(hex_lower(&[0x00, 0x07, 0xAB]), "0007ab", "leading zeros");
    }

    #[test]
    fn a_time_has_milliseconds_even_when_they_are_zero() {
        let start = DateTime::<Utc>::UNIX_EPOCH;
        assert_eq!(utc_millis(start), "1970-01-01T00:00:00.000Z", "zeros");
        assert_eq!(
            utc_millis(start + TimeDelta::microseconds(125_999)),
            "1970-01-01T00:00:00.125Z",
            "cut off, not rounded"
        );
    }
}
