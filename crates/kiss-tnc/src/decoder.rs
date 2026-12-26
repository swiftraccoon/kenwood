//! Frames out of a stream of bytes.

use alloc::vec::Vec;

use crate::command::FEND;
use crate::error::KissError;
use crate::frame::KissFrame;

/// Room for a packet of 1,024 bytes, which the specification asks every
/// implementation to accept, even if each byte needs an escape sequence.
const DEFAULT_MAX_FRAME_LEN: usize = 2 + 2 * (1 + 1024);

/// Finds the frames in the bytes that come from a port, in pieces of any size.
///
/// ```
/// use kiss_tnc::KissDecoder;
///
/// let mut decoder = KissDecoder::new();
/// decoder.push(&[0xC0, 0x00, 0x41]);
/// assert_eq!(decoder.next_frame()?, None);
/// decoder.push(&[0x42, 0xC0]);
/// let frame = decoder.next_frame()?.ok_or("the frame is complete")?;
/// assert_eq!(frame.data, [0x41, 0x42]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct KissDecoder {
    /// What was pushed and belongs to no frame yet.
    buffer: Vec<u8>,
    max_frame_len: usize,
    /// Whether the delimiter at the end of a frame can begin the next one.
    shared_delimiters: bool,
}

impl Default for KissDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl KissDecoder {
    /// A decoder that accepts frames of up to 2,052 bytes on the wire, enough for
    /// every packet of 1,024 bytes.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_max_frame_len(DEFAULT_MAX_FRAME_LEN)
    }

    /// A decoder that accepts frames of up to this many bytes on the wire, with
    /// both delimiters and all escape sequences.
    ///
    /// Packets of up to `n` bytes need `2 * n + 4`.
    #[must_use]
    pub const fn with_max_frame_len(max_frame_len: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_frame_len,
            shared_delimiters: true,
        }
    }

    /// Skip what stands between two frames, for a modem that also sends other
    /// text on this port.
    ///
    /// The specification lets one [`FEND`] end a frame and begin the next, so
    /// a new decoder reads text between two frames as a frame. With separate
    /// delimiters a frame begins with a [`FEND`] of its own, and one that shares
    /// it with the frame before is lost.
    ///
    /// ```
    /// use kiss_tnc::KissDecoder;
    ///
    /// let mut decoder = KissDecoder::new().with_separate_delimiters();
    /// decoder.push(b"\xC0\x00A\xC0 text \xC0\x00B\xC0");
    /// let mut packets = Vec::new();
    /// while let Some(frame) = decoder.next_frame()? {
    ///     packets.push(frame.data);
    /// }
    /// assert_eq!(packets, [b"A", b"B"]);
    /// # Ok::<(), kiss_tnc::KissError>(())
    /// ```
    #[must_use]
    pub const fn with_separate_delimiters(mut self) -> Self {
        self.shared_delimiters = false;
        self
    }

    /// Add bytes from the port.
    ///
    /// All of them are kept until [`next_frame`](Self::next_frame) has taken the
    /// frames in them, so call that until it returns `None` before the next
    /// `push`.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next frame, or `None` until more bytes complete one.
    ///
    /// Bytes in front of the first [`FEND`] belong to no frame and are skipped.
    ///
    /// # Errors
    ///
    /// Returns [`KissError::FrameTooLong`] for a frame that is too long, also
    /// before its end has come, and the errors of [`KissFrame::from_bytes`] for a
    /// damaged one. That frame is gone; the next call goes on behind it.
    pub fn next_frame(&mut self) -> Result<Option<KissFrame>, KissError> {
        let is_end = |byte: &u8| *byte == FEND;
        let noise = self.buffer.iter().take_while(|byte| !is_end(byte)).count();
        drop(self.buffer.drain(..noise));
        // Of several delimiters in a row, the last one begins the frame.
        let ends = self.buffer.iter().take_while(|byte| is_end(byte)).count();
        drop(self.buffer.drain(..ends.saturating_sub(1)));
        let Some(length) = self.buffer.iter().skip(1).position(is_end) else {
            if self.buffer.len() > self.max_frame_len {
                self.buffer.clear();
                return Err(KissError::FrameTooLong);
            }
            return Ok(None);
        };
        let end = 1 + length;
        let frame = match self.buffer.get(..=end) {
            Some(wire) if wire.len() <= self.max_frame_len => KissFrame::from_bytes(wire).map(Some),
            _ => Err(KissError::FrameTooLong),
        };
        // A delimiter that can begin the next frame too stays.
        let used = end + usize::from(!self.shared_delimiters);
        drop(self.buffer.drain(..used));
        frame
    }
}
