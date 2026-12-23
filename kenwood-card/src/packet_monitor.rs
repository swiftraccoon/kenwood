//! The packet monitor files of the TM-D750, in the folder `PKT_MONI`.

use crate::error::Error;
use crate::text::{self, Encoding};

#[cfg(test)]
mod tests;

/// The text that the packet monitor of a TM-D750 showed when somebody pressed
/// `[SAVE]`.
///
/// How the radio lays out a packet over the lines is unverified, so the lines
/// are given as they are. The file is UTF-8 or UTF-16, and is written as it was
/// read.
///
/// ```
/// use kenwood_card::packet_monitor::PacketMonitor;
///
/// let mut monitor = PacketMonitor::parse(b"W1AW>APRS:>Hello\r\n")?;
/// monitor.push_line("N0CALL>APRS:>Hello to you");
/// assert_eq!(monitor.lines().count(), 2);
/// assert_eq!(
///     monitor.to_bytes(),
///     b"W1AW>APRS:>Hello\r\nN0CALL>APRS:>Hello to you\r\n",
/// );
/// # Ok::<(), kenwood_card::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketMonitor {
    encoding: Encoding,
    text: String,
}

impl PacketMonitor {
    /// A file without lines, which will be UTF-8.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            encoding: Encoding::Utf8,
            text: String::new(),
        }
    }

    /// Read a file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Encoding`] for bytes that are neither UTF-8 nor, behind
    /// the byte-order mark `FF FE`, UTF-16.
    pub fn parse(file: &[u8]) -> Result<Self, Error> {
        let (encoding, text) = text::decode(file, false)?;
        Ok(Self {
            encoding,
            text: text.into_owned(),
        })
    }

    /// The file.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        text::encode(&self.text, self.encoding).unwrap_or_else(|| {
            unreachable!("only Shift-JIS lacks characters, and such a file is not read")
        })
    }

    /// The lines, without `CR LF` or `LF` at their ends.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.text.lines()
    }

    /// Append `line` and a line end, which is `CR LF` unless the lines of the
    /// file end with `LF` alone.
    pub fn push_line(&mut self, line: &str) {
        let end = match self.text.split_once('\n') {
            Some((first, _)) if !first.ends_with('\r') => "\n",
            _ => "\r\n",
        };
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push_str(end);
        }
        self.text.push_str(line);
        self.text.push_str(end);
    }
}

impl Default for PacketMonitor {
    fn default() -> Self {
        Self::new()
    }
}
