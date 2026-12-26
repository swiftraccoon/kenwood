//! Cuts the received bytes into answers.
//!
//! An answer ends with a carriage return; it has no length and no checksum. A
//! port returns the bytes in any pieces, so a [`Codec`] keeps them until an
//! answer is complete:
//!
//! ```rust
//! use kenwood_thd75::protocol::Codec;
//!
//! let mut codec = Codec::new();
//! codec.feed(b"SQ 0,")?;
//! assert_eq!(codec.next_frame(), None);
//!
//! codec.feed(b"3\rBY 0,1\r")?;
//! assert_eq!(codec.next_frame(), Some(b"SQ 0,3".to_vec()));
//! assert_eq!(codec.next_frame(), Some(b"BY 0,1".to_vec()));
//! # Ok::<(), kenwood_thd75::error::ProtocolError>(())
//! ```
//!
//! [`parse`](super::parse) reads such an answer.

use crate::error::ProtocolError;

/// The numbers in the error of the first [`Codec::feed`] that was too long.
#[derive(Debug, Clone, Copy)]
struct FrameOverflow {
    buffered: usize,
    incoming: usize,
}

impl FrameOverflow {
    const fn into_error(self) -> ProtocolError {
        ProtocolError::FrameTooLong {
            maximum: Codec::MAX_BUFFERED_BYTES,
            buffered: self.buffered,
            incoming: self.incoming,
        }
    }
}

/// Collects received bytes and returns complete answers. The [module](self) has
/// an example.
#[derive(Debug)]
pub struct Codec {
    buffer: Vec<u8>,
    overflow: Option<FrameOverflow>,
}

impl Codec {
    /// A codec without bytes.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buffer: Vec::new(),
            overflow: None,
        }
    }

    /// Most bytes that can wait, 64 KiB. An answer is far shorter: more bytes than
    /// this are damaged, or the program does not take the answers.
    pub const MAX_BUFFERED_BYTES: usize = 64 * 1024;

    /// Adds received bytes.
    ///
    /// Above [`MAX_BUFFERED_BYTES`](Self::MAX_BUFFERED_BYTES) all waiting bytes are
    /// dropped, and every later call fails until [`clear`](Self::clear). Open the
    /// connection again before that: the next bytes could be the rest of an answer.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::FrameTooLong`] if too many bytes wait.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), ProtocolError> {
        if let Some(overflow) = self.overflow {
            return Err(overflow.into_error());
        }

        tracing::trace!(bytes = data.len(), "codec: feeding bytes");
        let buffered = self.buffer.len();
        let fits = buffered
            .checked_add(data.len())
            .is_some_and(|total| total <= Self::MAX_BUFFERED_BYTES);
        if !fits {
            let overflow = FrameOverflow {
                buffered,
                incoming: data.len(),
            };
            tracing::warn!(
                buffered,
                incoming = data.len(),
                maximum = Self::MAX_BUFFERED_BYTES,
                "codec framing buffer exceeded its maximum; poisoning stream"
            );
            self.buffer.clear();
            self.overflow = Some(overflow);
            return Err(overflow.into_error());
        }
        self.buffer.extend_from_slice(data);
        Ok(())
    }

    /// Drops all bytes, such as an incomplete answer after a time-out, and lets
    /// [`feed`](Self::feed) work again after its error.
    pub fn clear(&mut self) {
        if !self.buffer.is_empty() || self.overflow.is_some() {
            tracing::debug!(
                discarded = self.buffer.len(),
                poisoned = self.overflow.is_some(),
                "codec: clearing stale buffered bytes"
            );
            self.buffer.clear();
            self.overflow = None;
        }
    }

    /// Drops everything up to the last `delimiter` and that byte, because it belongs
    /// to another protocol.
    pub(crate) fn drop_through_last(&mut self, delimiter: u8) {
        if let Some(end) = self.buffer.iter().rposition(|&byte| byte == delimiter) {
            drop(self.buffer.drain(..=end));
        }
    }

    /// Takes all bytes that wait, because they belong to another protocol.
    pub(crate) fn take_rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffer)
    }

    /// Whether no bytes wait. After an error of [`feed`](Self::feed) it is `false`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.buffer.is_empty() && self.overflow.is_none()
    }

    /// The next complete answer without its carriage return, or `None`.
    ///
    /// Line feeds before it are dropped, because the NMEA sentences on the same
    /// connection end with `\r\n`.
    pub fn next_frame(&mut self) -> Option<Vec<u8>> {
        let skip = self.buffer.iter().take_while(|&&b| b == b'\n').count();
        if skip > 0 {
            drop(self.buffer.drain(..skip));
        }
        let pos = self.buffer.iter().position(|&b| b == b'\r')?;
        let frame = self.buffer.get(..pos)?.to_vec();
        drop(self.buffer.drain(..=pos));
        tracing::debug!(frame_len = frame.len(), "codec: extracted frame");
        tracing::trace!(frame = ?frame, "codec: frame content");
        Some(frame)
    }
}

impl Default for Codec {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_ok(codec: &mut Codec, data: &[u8]) {
        let result = codec.feed(data);
        assert!(result.is_ok(), "valid feed failed: {result:?}");
    }

    #[test]
    fn single_complete_frame() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"FV 1.03.000\r");
        assert_eq!(codec.next_frame(), Some(b"FV 1.03.000".to_vec()));
        assert_eq!(codec.next_frame(), None);
    }

    #[test]
    fn partial_then_complete() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"FV 1.0");
        assert_eq!(codec.next_frame(), None);
        feed_ok(&mut codec, b"3.000\r");
        assert_eq!(codec.next_frame(), Some(b"FV 1.03.000".to_vec()));
    }

    #[test]
    fn multiple_frames_in_one_feed() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"ID TH-D75\rFV 1.03.000\r");
        assert_eq!(codec.next_frame(), Some(b"ID TH-D75".to_vec()));
        assert_eq!(codec.next_frame(), Some(b"FV 1.03.000".to_vec()));
        assert_eq!(codec.next_frame(), None);
    }

    #[test]
    fn error_frame() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"?\r");
        assert_eq!(codec.next_frame(), Some(b"?".to_vec()));
    }

    #[test]
    fn empty_feed() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"");
        assert_eq!(codec.next_frame(), None);
    }

    #[test]
    fn frame_with_commas() -> Result<(), Box<dyn std::error::Error>> {
        let mut codec = Codec::new();
        codec
            .feed(b"FO 0,0145000000,0000600000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r")?;
        let frame = codec.next_frame().ok_or("next_frame returned None")?;
        assert!(frame.starts_with(b"FO"));
        Ok(())
    }

    #[test]
    fn skips_newline_residue_between_frames() {
        // An NMEA sentence ends with `\r\n`, so its `\n` stands before the
        // next answer.
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"$GPGGA,123519,4807.038,N*47\r\nFV 1.03.000\r");
        assert_eq!(
            codec.next_frame(),
            Some(b"$GPGGA,123519,4807.038,N*47".to_vec())
        );
        assert_eq!(codec.next_frame(), Some(b"FV 1.03.000".to_vec()));
    }

    #[test]
    fn skips_leading_newline_at_buffer_start() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"\nID TH-D75\r");
        assert_eq!(codec.next_frame(), Some(b"ID TH-D75".to_vec()));
    }

    #[test]
    fn clear_discards_partial_frame() {
        let mut codec = Codec::new();
        feed_ok(&mut codec, b"FQ 0,01455");
        codec.clear();
        feed_ok(&mut codec, b"MD 0,0\r");
        assert_eq!(codec.next_frame(), Some(b"MD 0,0".to_vec()));
    }

    #[test]
    fn oversized_input_poison_requires_explicit_resynchronization() {
        let mut codec = Codec::new();
        // Fill it to the limit without a carriage return, then go beyond.
        let chunk = [b'A'; 4096];
        for _ in 0..16 {
            feed_ok(&mut codec, &chunk);
        }
        assert_eq!(codec.buffer.len(), Codec::MAX_BUFFERED_BYTES);

        let overflow = codec.feed(&chunk);
        assert!(matches!(
            overflow,
            Err(ProtocolError::FrameTooLong {
                maximum: Codec::MAX_BUFFERED_BYTES,
                buffered: Codec::MAX_BUFFERED_BYTES,
                incoming: 4096,
            })
        ));
        assert!(
            codec.buffer.is_empty(),
            "oversized prefix must be discarded"
        );
        assert!(!codec.is_empty(), "a poisoned codec is not synchronized");
        assert_eq!(codec.next_frame(), None);

        let retry = codec.feed(b"ID TH-D75\r");
        assert!(matches!(retry, Err(ProtocolError::FrameTooLong { .. })));

        codec.clear();
        assert!(codec.is_empty());
        feed_ok(&mut codec, b"ID TH-D75\r");
        assert_eq!(codec.next_frame(), Some(b"ID TH-D75".to_vec()));
    }
}
