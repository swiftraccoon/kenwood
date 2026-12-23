//! Frames out of a stream of bytes.

use crate::command::MMDVM_FRAME_START;
use crate::error::MmdvmError;
use crate::frame::MmdvmFrame;

/// Finds the frames in the bytes that a modem sends.
///
/// Push the bytes as they arrive, in pieces of any size, and take frames out
/// until there is none:
///
/// ```
/// use mmdvm_core::{Command, FrameReader};
///
/// let mut reader = FrameReader::new();
/// // A whole frame, and the first byte of the next one.
/// reader.push(&[0xE0, 4, 0x70, 0x02, 0xE0]);
/// let reply = reader.next_frame().ok_or("incomplete")??;
/// assert_eq!(reply.command(), Command::ACK);
/// assert!(reader.next_frame().is_none());
///
/// reader.push(&[3, 0x13]);
/// let end = reader.next_frame().ok_or("incomplete")??;
/// assert_eq!(end.command(), Command::DSTAR_EOT);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameReader {
    received: Vec<u8>,
}

impl FrameReader {
    /// Create a reader that has no bytes yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            received: Vec::new(),
        }
    }

    /// Add bytes that have arrived.
    pub fn push(&mut self, bytes: &[u8]) {
        self.received.extend_from_slice(bytes);
    }

    /// Take the next frame out.
    ///
    /// Returns `None` when no frame is complete. Push more bytes then.
    ///
    /// Bytes with which no frame begins return the error of
    /// [`MmdvmFrame::from_bytes`]. The reader drops them up to the next `0xE0`,
    /// and the next call goes on there.
    pub fn next_frame(&mut self) -> Option<Result<MmdvmFrame, MmdvmError>> {
        let (result, length) = match MmdvmFrame::from_bytes(&self.received) {
            Ok(Some((frame, length))) => (Ok(frame), length),
            Ok(None) => return None,
            Err(error) => {
                let is_start = |&byte: &u8| byte == MMDVM_FRAME_START;
                let after_first = self.received.iter().skip(1).position(is_start);
                let length = after_first.map_or(self.received.len(), |place| place + 1);
                (Err(error), length)
            }
        };
        drop(self.received.drain(..length));
        Some(result)
    }
}
