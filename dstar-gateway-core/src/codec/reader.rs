//! Reading a datagram from front to back.

use crate::types::StreamId;
use crate::voice::VoiceFrame;

use super::DecodeError;

/// The part of a datagram that has not been read yet.
pub(super) struct Reader<'a> {
    rest: &'a [u8],
    length: usize,
}

impl<'a> Reader<'a> {
    pub(super) const fn new(datagram: &'a [u8]) -> Self {
        Self {
            rest: datagram,
            length: datagram.len(),
        }
    }

    /// Reads the next `N` bytes.
    ///
    /// # Errors
    ///
    /// [`Self::unknown`] when fewer are left.
    pub(super) const fn take<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let Some((bytes, rest)) = self.rest.split_first_chunk() else {
            return Err(self.unknown());
        };
        self.rest = rest;
        Ok(*bytes)
    }

    /// Reads the number of a voice stream, low byte first.
    ///
    /// # Errors
    ///
    /// [`DecodeError::StreamIdZero`], or [`Self::unknown`] at the end.
    pub(super) fn take_stream_id(&mut self) -> Result<StreamId, DecodeError> {
        StreamId::new(u16::from_le_bytes(self.take()?)).ok_or(DecodeError::StreamIdZero)
    }

    /// Reads 20 ms of voice with its slow data.
    ///
    /// # Errors
    ///
    /// [`Self::unknown`] when fewer bytes are left.
    pub(super) fn take_frame(&mut self) -> Result<VoiceFrame, DecodeError> {
        self.take().map(VoiceFrame::from_bytes)
    }

    /// Number of bytes that have not been read.
    pub(super) const fn left(&self) -> usize {
        self.rest.len()
    }

    /// The error for a datagram that is no known packet.
    pub(super) const fn unknown(&self) -> DecodeError {
        DecodeError::UnknownPacket {
            length: self.length,
        }
    }
}
