//! Lines of GPS data in slow data.

use checked_newtype::checked_text_traits;

use crate::types::WireTextError;

use super::block::SlowDataBlock;
use super::error::SlowDataError;

/// One line of GPS data, without its line end.
///
/// The line is printable ASCII and begins with `$`. It holds an NMEA 0183
/// sentence such as `$GPRMC,...*6A`, or a D-PRS sentence: `$$CRC`, a checksum,
/// a comma and an APRS packet as text. This crate does not check or read them.
///
/// ```
/// use dstar_gateway_core::{FrameSequence, GpsLine, SlowData, SlowDataBlock, SlowDataCollector};
///
/// let line: GpsLine = "$GPGGA,,,,,,0,,,,,,,,*66".parse()?;
///
/// let mut collector = SlowDataCollector::new();
/// let mut sequence = FrameSequence::ZERO;
/// let mut received = Vec::new();
/// for fragment in line.blocks().into_iter().flat_map(SlowDataBlock::fragments) {
///     sequence = sequence.next();
///     received.extend(collector.push(sequence, fragment));
/// }
/// assert_eq!(received, [Ok(SlowData::Gps(line))]);
/// # Ok::<(), dstar_gateway_core::GpsLineError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GpsLine(String);

impl GpsLine {
    /// Longest line in bytes, with its line end.
    pub const MAX_LEN: usize = 300;

    /// Checks a line. Line ends after the text are not part of it.
    ///
    /// # Errors
    ///
    /// [`GpsLineError`] for a line that does not begin with `$`, holds a byte
    /// that is not printable ASCII, or is longer than [`Self::MAX_LEN`] with a
    /// line end of one byte.
    pub fn new(text: &str) -> Result<Self, GpsLineError> {
        let text = text.trim_end_matches(['\r', '\n']);
        if !text.starts_with('$') {
            return Err(GpsLineError::Start);
        }
        if let Some((index, byte)) = text
            .bytes()
            .enumerate()
            .find(|(_, byte)| !is_printable(*byte))
        {
            return Err(WireTextError { index, byte }.into());
        }
        if text.len() >= Self::MAX_LEN {
            return Err(GpsLineError::TooLong {
                length: text.len(),
                maximum: Self::MAX_LEN - 1,
            });
        }
        Ok(Self(text.to_owned()))
    }

    /// The text of the line.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The line, then the rest of it from each later `$` on.
    ///
    /// A damaged line end joins two lines. A reader that takes the first of
    /// these texts with a valid checksum finds the second sentence then, and
    /// never mistakes text within a valid sentence for one.
    pub fn candidates(&self) -> impl Iterator<Item = &str> {
        self.0
            .match_indices('$')
            .filter_map(|(start, _)| self.0.get(start..))
    }

    /// The blocks that carry the line and its line end.
    ///
    /// The line end is a carriage return after a D-PRS sentence, whose checksum
    /// covers it, and also a line feed after an NMEA sentence. Zeros fill the
    /// last block.
    ///
    /// Reference: `ircDDBGateway/Common/SlowDataEncoder.cpp` (`setGPSData`).
    #[must_use]
    pub fn blocks(&self) -> Vec<SlowDataBlock> {
        let end = if self.0.starts_with("$$") {
            "\r"
        } else {
            "\r\n"
        };
        [self.0.as_bytes(), end.as_bytes()]
            .concat()
            .chunks(SlowDataBlock::PAYLOAD_LEN)
            .map(|part| {
                let mut type_byte = 0x30;
                let mut payload = [0; SlowDataBlock::PAYLOAD_LEN];
                for (slot, &byte) in payload.iter_mut().zip(part) {
                    *slot = byte;
                    type_byte += 1;
                }
                SlowDataBlock::new(type_byte, payload)
            })
            .collect()
    }
}

checked_text_traits!(GpsLine, GpsLineError);

/// A text is no line of GPS data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GpsLineError {
    /// The text does not begin with `$`.
    #[error("a GPS line begins with '$'")]
    Start,
    /// The text holds a byte outside printable ASCII.
    #[error(transparent)]
    InvalidText(#[from] WireTextError),
    /// The text is too long.
    #[error("GPS line is {length} bytes; maximum is {maximum} bytes")]
    TooLong {
        /// Bytes in the text.
        length: usize,
        /// Longest text without its line end.
        maximum: usize,
    },
}

/// Collects the bytes of one line after the other.
#[derive(Debug, Clone)]
pub(super) struct GpsLineBuffer(String);

impl GpsLineBuffer {
    pub(super) const fn new() -> Self {
        Self(String::new())
    }

    /// Drops the line in progress. Returns whether there was one.
    pub(super) fn abandon(&mut self) -> bool {
        let started = !self.0.is_empty();
        self.0.clear();
        started
    }

    /// Adds a byte and returns the line that it ends.
    ///
    /// Ignores all bytes between a line end, or an error, and the next `$`.
    ///
    /// # Errors
    ///
    /// Drops the line in progress for a byte that is not printable ASCII and
    /// for one that does not fit.
    pub(super) fn push(&mut self, byte: u8) -> Result<Option<GpsLine>, SlowDataError> {
        if self.0.is_empty() {
            if byte == b'$' {
                self.0.push('$');
            }
            return Ok(None);
        }
        if matches!(byte, b'\r' | b'\n') {
            return Ok(Some(GpsLine(std::mem::take(&mut self.0))));
        }
        if is_printable(byte) && self.0.len() < GpsLine::MAX_LEN - 1 {
            self.0.push(char::from(byte));
            return Ok(None);
        }
        self.0.clear();
        Err(if is_printable(byte) {
            SlowDataError::GpsTooLong
        } else {
            SlowDataError::GpsByte { byte }
        })
    }
}

const fn is_printable(byte: u8) -> bool {
    matches!(byte, b' '..=b'~')
}

#[cfg(test)]
mod tests {
    use super::{GpsLine, GpsLineError};
    use crate::types::WireTextError;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_line_begins_with_a_dollar_sign_and_has_no_line_end() -> TestResult {
        let line = GpsLine::new("$GPGGA,,,,,,0,,,,,,,,*66\r\n")?;
        assert_eq!(
            line.as_str(),
            "$GPGGA,,,,,,0,,,,,,,,*66",
            "the line end is not part of the line"
        );
        assert_eq!(GpsLine::new(""), Err(GpsLineError::Start), "empty text");
        assert_eq!(
            GpsLine::new("GPGGA"),
            Err(GpsLineError::Start),
            "another first character"
        );
        assert_eq!(
            GpsLine::new("$A\rB"),
            Err(GpsLineError::InvalidText(WireTextError {
                index: 2,
                byte: b'\r'
            })),
            "a line end within the text"
        );
        Ok(())
    }

    #[test]
    fn the_longest_line_leaves_room_for_its_line_end() {
        let longest = "$".repeat(GpsLine::MAX_LEN - 1);
        assert!(GpsLine::new(&longest).is_ok(), "299 bytes and a line end");
        assert_eq!(
            GpsLine::new(&"$".repeat(GpsLine::MAX_LEN)),
            Err(GpsLineError::TooLong {
                length: 300,
                maximum: 299
            }),
            "one byte more"
        );
    }

    #[test]
    fn candidates_begin_at_each_dollar_sign() -> TestResult {
        let line = GpsLine::new("$$CRC1234,x$GPRMC,y")?;
        assert_eq!(
            line.candidates().collect::<Vec<_>>(),
            ["$$CRC1234,x$GPRMC,y", "$CRC1234,x$GPRMC,y", "$GPRMC,y"],
            "the whole line comes first"
        );
        Ok(())
    }

    #[test]
    fn a_pad_width_applies_to_the_line() -> TestResult {
        assert_eq!(format!("{:>5}", GpsLine::new("$A")?), "   $A", "padded");
        Ok(())
    }
}
