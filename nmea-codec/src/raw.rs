//! The frame of every sentence: `$`, an address, fields and a checksum.

use std::fmt;

use crate::error::NmeaError;

/// The longest sentence, from `$` to its carriage return and line feed.
pub const MAX_SENTENCE_LENGTH: usize = 82;

/// The longest sentence without its line end.
pub(crate) const MAX_LINE_LENGTH: usize = MAX_SENTENCE_LENGTH - 2;

/// A sentence with a right checksum, whatever its fields mean.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RawSentence {
    text: String,
}

impl RawSentence {
    /// The sentence with `body` between its `$` and its checksum.
    ///
    /// ```
    /// use nmea_codec::RawSentence;
    ///
    /// let sentence = RawSentence::new("GPGLL,4807.038,N,01131.000,E,123519,A")?;
    /// assert_eq!(sentence.as_str(), "$GPGLL,4807.038,N,01131.000,E,123519,A*25");
    /// # Ok::<(), nmea_codec::NmeaError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::parse`].
    pub fn new(body: &str) -> Result<Self, NmeaError> {
        Self::parse(format!("${body}*{:02X}", checksum(body)))
    }

    /// Read one line without its line end.
    ///
    /// # Errors
    ///
    /// Returns [`NmeaError::TooLong`], [`NmeaError::Framing`],
    /// [`NmeaError::Checksum`] or [`NmeaError::Address`], checked in this order.
    pub fn parse(line: impl AsRef<[u8]>) -> Result<Self, NmeaError> {
        let line = printable(line.as_ref())?;
        let body = checked_body(line, |body| body.split_once('*'))?;
        let address = body.split(',').next().unwrap_or_default();
        let has_length = if address.starts_with('P') {
            address.len() >= 4
        } else {
            address.len() == 5
        };
        if has_length
            && address
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        {
            Ok(Self {
                text: line.to_owned(),
            })
        } else {
            Err(NmeaError::Address {
                line: line.to_owned(),
            })
        }
    }

    /// The whole sentence, from `$` to its checksum.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// What stands between `$` and `*`.
    #[must_use]
    pub fn body(&self) -> &str {
        self.text.get(1..self.text.len() - 3).unwrap_or_default()
    }

    /// The two characters that name the sender, `GP` or `GN` for example, or `None`
    /// for a sentence of a manufacturer.
    #[must_use]
    pub fn talker(&self) -> Option<&str> {
        let address = self.address();
        (!address.starts_with('P')).then(|| address.get(..2))?
    }

    /// The characters that name the kind of sentence, `GGA` for example. In a
    /// sentence of a manufacturer, the code of the manufacturer comes first.
    #[must_use]
    pub fn formatter(&self) -> &str {
        let address = self.address();
        let start = if address.starts_with('P') { 1 } else { 2 };
        address.get(start..).unwrap_or_default()
    }

    /// The fields after the address, empty ones too.
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        self.body().split(',').skip(1)
    }

    fn address(&self) -> &str {
        self.body().split(',').next().unwrap_or_default()
    }
}

/// Writes [`RawSentence::as_str`].
impl fmt::Display for RawSentence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// `line` as text, when it is short enough and printable.
pub(crate) fn printable(line: &[u8]) -> Result<&str, NmeaError> {
    if line.len() > MAX_LINE_LENGTH {
        return Err(NmeaError::TooLong { length: line.len() });
    }
    str::from_utf8(line)
        .ok()
        .filter(|text| {
            text.bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        })
        .ok_or_else(|| framing(line))
}

/// What stands between `$` and the checksum of `line`, when the checksum is
/// right. `split` takes the checksum off at the asterisk in front of it.
pub(crate) fn checked_body(
    line: &str,
    split: fn(&str) -> Option<(&str, &str)>,
) -> Result<&str, NmeaError> {
    let (body, digits) = line
        .strip_prefix('$')
        .and_then(split)
        .filter(|(_, digits)| {
            digits.len() == 2 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .ok_or_else(|| framing(line.as_bytes()))?;
    let stated = u8::from_str_radix(digits, 16).map_err(|_| framing(line.as_bytes()))?;
    let computed = checksum(body);
    if stated == computed {
        Ok(body)
    } else {
        Err(NmeaError::Checksum {
            line: line.to_owned(),
            stated,
            computed,
        })
    }
}

/// The exclusive or of all bytes in front of the first asterisk.
fn checksum(body: &str) -> u8 {
    body.bytes()
        .take_while(|byte| *byte != b'*')
        .fold(0, |sum, byte| sum ^ byte)
}

fn framing(line: &[u8]) -> NmeaError {
    NmeaError::Framing {
        line: line.escape_ascii().to_string(),
    }
}
