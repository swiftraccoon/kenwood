//! From the bytes of a text file to its lines, and back.

use std::borrow::Cow;

use encoding_rs::SHIFT_JIS;

use crate::error::Error;

#[cfg(test)]
mod tests;

/// The byte-order mark of UTF-16 with the low byte first.
const UTF_16_MARK: &[u8] = &[0xFF, 0xFE];
/// The byte-order mark of UTF-8.
const UTF_8_MARK: &[u8] = &[0xEF, 0xBB, 0xBF];

/// How the characters of a text file are stored.
///
/// A list without a byte-order mark is read as UTF-8 if its bytes are UTF-8,
/// and else as Shift-JIS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// UTF-16 with the low byte first, after the byte-order mark `FF FE`. The
    /// lists of a TM-D750 have it, and so have those that Kenwood publishes and
    /// its programs write for an English display.
    Utf16Le,
    /// UTF-8 without a byte-order mark. The logs have it.
    Utf8,
    /// UTF-8 after the byte-order mark `EF BB BF`, as some editors write it.
    Utf8WithMark,
    /// Shift-JIS, without a byte-order mark. The lists that Kenwood publishes
    /// and its programs write for a Japanese display have it.
    ///
    /// A character with two codes, such as one that NEC and IBM both added, is
    /// written with the code that the WHATWG Encoding Standard chooses. The
    /// user-defined characters, `F0 40` to `F9 FC`, are read but not written.
    ShiftJis,
}

/// What ends the lines of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEnd {
    /// `CR LF`, as the radios write it.
    CrLf,
    /// `LF` alone, as some editors write it.
    Lf,
}

impl LineEnd {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CrLf => "\r\n",
            Self::Lf => "\n",
        }
    }
}

/// A text split into its lines, which all end alike.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Split<'a> {
    pub(crate) end: LineEnd,
    /// The lines up to the last one that is not empty, but at least one.
    pub(crate) lines: Vec<&'a str>,
    /// How many line ends follow them.
    pub(crate) ends_after: usize,
}

/// Read the characters of `file`. Without a byte-order mark they are UTF-8, or
/// else Shift-JIS, if `shift_jis` admits it.
pub(crate) fn decode(file: &[u8], shift_jis: bool) -> Result<(Encoding, Cow<'_, str>), Error> {
    if let Some(units) = file.strip_prefix(UTF_16_MARK) {
        return Ok((Encoding::Utf16Le, Cow::Owned(from_utf_16(units)?)));
    }
    let (encoding, bytes) = file
        .strip_prefix(UTF_8_MARK)
        .map_or((Encoding::Utf8, file), |rest| {
            (Encoding::Utf8WithMark, rest)
        });
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((encoding, Cow::Borrowed(text))),
        Err(_) if shift_jis && encoding == Encoding::Utf8 => {
            Ok((Encoding::ShiftJis, from_shift_jis(bytes)?))
        }
        Err(error) => {
            let valid = bytes.get(..error.valid_up_to()).unwrap_or_default();
            Err(Error::Encoding {
                line: valid.split(|byte| *byte == b'\n').count(),
                expected: "UTF-8",
            })
        }
    }
}

/// The characters that `bytes` holds in UTF-16, low byte first.
fn from_utf_16(bytes: &[u8]) -> Result<String, Error> {
    let not_text = |before: &str| Error::Encoding {
        line: before.split('\n').count(),
        expected: "UTF-16",
    };
    let (units, odd) = bytes.as_chunks::<2>();
    let mut text = String::with_capacity(units.len());
    for character in char::decode_utf16(units.iter().map(|unit| u16::from_le_bytes(*unit))) {
        text.push(character.map_err(|_half| not_text(&text))?);
    }
    if odd.is_empty() {
        Ok(text)
    } else {
        Err(not_text(&text))
    }
}

/// The characters that `bytes` holds in Shift-JIS.
fn from_shift_jis(bytes: &[u8]) -> Result<Cow<'_, str>, Error> {
    let read = |bytes| SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes);
    read(bytes).ok_or_else(|| {
        // A line feed is never the second byte of a character, so every line can
        // be read by itself.
        let mut lines = bytes.split(|byte| *byte == b'\n');
        let wrong = lines.position(|line| read(line).is_none());
        Error::Encoding {
            line: wrong.unwrap_or_default() + 1,
            expected: "UTF-8 or Shift-JIS",
        }
    })
}

/// `text` in Shift-JIS, or `None` if a character of it has no code there.
pub(crate) fn to_shift_jis(text: &str) -> Option<Vec<u8>> {
    let (bytes, _, replaced) = SHIFT_JIS.encode(text);
    // The yen sign and the overline are written as other characters, without a
    // word about it.
    let kept = !replaced && from_shift_jis(&bytes).is_ok_and(|read| read == text);
    kept.then(|| bytes.into_owned())
}

/// `text` as a file, or `None` if a character of it has no code in `encoding`,
/// which only Shift-JIS can cause.
pub(crate) fn encode(text: &str, encoding: Encoding) -> Option<Vec<u8>> {
    Some(match encoding {
        Encoding::Utf16Le => {
            let units = text.encode_utf16().flat_map(u16::to_le_bytes);
            UTF_16_MARK.iter().copied().chain(units).collect()
        }
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8WithMark => [UTF_8_MARK, text.as_bytes()].concat(),
        Encoding::ShiftJis => to_shift_jis(text)?,
    })
}

/// Split `text` into its lines.
///
/// The first line end says how all of them look. A line that ends in the other
/// way is an [`Error::LineEnd`].
pub(crate) fn split_lines(text: &str) -> Result<Split<'_>, Error> {
    let end = match text.split_once('\n') {
        Some((first, _)) if !first.ends_with('\r') => LineEnd::Lf,
        _ => LineEnd::CrLf,
    };
    let mut content = text;
    let mut ends_after = 0;
    while let Some(rest) = content.strip_suffix(end.as_str()) {
        content = rest;
        ends_after += 1;
    }
    let lines: Vec<&str> = content.split(end.as_str()).collect();
    let other_end = lines.iter().position(|line| match end {
        LineEnd::CrLf => line.contains('\n'),
        LineEnd::Lf => line.ends_with('\r'),
    });
    if let Some(index) = other_end {
        return Err(Error::LineEnd { line: index + 1 });
    }
    Ok(Split {
        end,
        lines,
        ends_after,
    })
}
