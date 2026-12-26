// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! Frames in their two forms. `MMDVMHost/Modem.cpp` sends the long one in
//! `writeFMData` and reads both in `getResponse`.

use crate::command::{Command, MMDVM_FRAME_START};
use crate::error::MmdvmError;

/// The length of the shortest frame, which has no payload, in bytes.
pub const MIN_FRAME_LEN: u8 = 3;

/// The longest payload of a frame in the short form, in bytes.
pub const MAX_SHORT_PAYLOAD_LEN: usize = 252;

/// The longest payload of any frame, in bytes.
pub const MAX_PAYLOAD_LEN: usize = 506;

/// A command with its payload of up to 506 bytes.
///
/// A frame has one of two forms:
///
/// | Byte | Short, up to 252 bytes of payload | Extended, up to 506 |
/// | --- | --- | --- |
/// | 0 | `0xE0` | `0xE0` |
/// | 1 | length of the frame, 3 to 255 | 0 |
/// | 2 | command | length of the frame less 255 |
/// | 3 | payload | command |
/// | 4 | | payload |
///
/// Any payload is accepted for any command.
///
/// ```
/// use mmdvm_core::{Command, MmdvmFrame};
///
/// let voice = MmdvmFrame::with_payload(Command::DSTAR_DATA, vec![0xAA; 12])?;
/// assert_eq!(voice.to_bytes()[..3], [0xE0, 15, 0x11]);
///
/// let long = MmdvmFrame::with_payload(Command::FM_DATA, vec![0x55; 300])?;
/// assert_eq!(long.to_bytes()[..4], [0xE0, 0, 49, 0x65]);
///
/// let (read, length) = MmdvmFrame::from_bytes(&long.to_bytes())?
///     .ok_or("incomplete")?;
/// assert_eq!((read, length), (long, 304));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MmdvmFrame {
    command: Command,
    payload: Vec<u8>,
}

impl MmdvmFrame {
    /// Create a frame without a payload.
    #[must_use]
    pub const fn new(command: Command) -> Self {
        Self {
            command,
            payload: Vec::new(),
        }
    }

    /// Create a frame with a payload.
    ///
    /// # Errors
    ///
    /// Returns [`MmdvmError::PayloadTooLarge`] for more than
    /// [`MAX_PAYLOAD_LEN`] bytes.
    pub fn with_payload(command: Command, payload: Vec<u8>) -> Result<Self, MmdvmError> {
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(MmdvmError::PayloadTooLarge { len: payload.len() });
        }
        Ok(Self { command, payload })
    }

    /// Return the command.
    #[must_use]
    pub const fn command(&self) -> Command {
        self.command
    }

    /// Return the payload.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Return the payload without a copy.
    #[must_use]
    pub fn into_payload(self) -> Vec<u8> {
        self.payload
    }

    /// Encode the frame, in the short form if the payload fits into it.
    ///
    /// A frame that was read in the extended form can therefore become shorter.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut wire = Vec::with_capacity(self.payload.len() + 4);
        wire.push(MMDVM_FRAME_START);
        if self.payload.len() <= MAX_SHORT_PAYLOAD_LEN {
            wire.push(length_byte(self.payload.len() + 3));
        } else {
            wire.push(0);
            wire.push(length_byte(self.payload.len() + 4 - 255));
        }
        wire.push(self.command.get());
        wire.extend_from_slice(&self.payload);
        wire
    }

    /// Decode the frame at the beginning of `data`.
    ///
    /// Returns the frame and its length in bytes; what follows belongs to the
    /// next frame. Returns `None` while `data` has only a part of the frame, or
    /// nothing: read more bytes and call this again with all of them.
    ///
    /// # Errors
    ///
    /// Returns [`MmdvmError::InvalidStartByte`] when the first byte is not
    /// `0xE0`, or [`MmdvmError::InvalidLength`] when the length is 1 or 2.
    pub fn from_bytes(data: &[u8]) -> Result<Option<(Self, usize)>, MmdvmError> {
        let Some(&first) = data.first() else {
            return Ok(None);
        };
        if first != MMDVM_FRAME_START {
            return Err(MmdvmError::InvalidStartByte { got: first });
        }
        let Some(&length) = data.get(1) else {
            return Ok(None);
        };
        let (frame_len, header_len) = if length == 0 {
            let Some(&length2) = data.get(2) else {
                return Ok(None);
            };
            (usize::from(length2) + 255, 4)
        } else {
            if length < MIN_FRAME_LEN {
                return Err(MmdvmError::InvalidLength { len: length });
            }
            (usize::from(length), 3)
        };
        let Some((&command, payload)) = data
            .get(header_len - 1..frame_len)
            .and_then(<[u8]>::split_first)
        else {
            return Ok(None);
        };
        let frame = Self::with_payload(Command::from(command), payload.to_vec())?;
        Ok(Some((frame, frame_len)))
    }
}

fn length_byte(length: usize) -> u8 {
    u8::try_from(length)
        .unwrap_or_else(|_| unreachable!("validated frame lengths fit their wire field"))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn constructor_enforces_the_complete_wire_payload_domain() -> TestResult {
        for length in [0, 251, 252, 253, MAX_PAYLOAD_LEN] {
            let frame = MmdvmFrame::with_payload(Command::FM_DATA, vec![0xAA; length])?;
            let wire = frame.to_bytes();
            let (decoded, consumed) =
                MmdvmFrame::from_bytes(&wire)?.ok_or("complete frame missing")?;
            assert_eq!(decoded, frame);
            assert_eq!(consumed, wire.len());
            if length <= MAX_SHORT_PAYLOAD_LEN {
                assert_eq!(wire.get(1).copied(), Some(u8::try_from(length + 3)?));
            } else {
                assert_eq!(wire.get(1).copied(), Some(0));
                assert_eq!(wire.get(2).copied(), Some(u8::try_from(length + 4 - 255)?));
            }
        }
        let rejected = MmdvmFrame::with_payload(Command::FM_DATA, vec![0; MAX_PAYLOAD_LEN + 1]);
        assert!(
            matches!(rejected, Err(MmdvmError::PayloadTooLarge { len: 507 })),
            "{rejected:?}"
        );
        Ok(())
    }

    #[test]
    fn every_extended_length_and_prefix_preserves_incremental_framing() -> TestResult {
        for length2 in 0..=u8::MAX {
            let total = usize::from(length2) + 255;
            let mut wire = vec![MMDVM_FRAME_START, 0, length2, Command::FM_DATA.get()];
            wire.resize(total, 0xA5);
            for prefix in 0..wire.len() {
                assert_eq!(
                    MmdvmFrame::from_bytes(wire.get(..prefix).ok_or("prefix")?)?,
                    None
                );
            }
            wire.extend_from_slice(&[0xAA, 0xBB]);
            let (frame, consumed) =
                MmdvmFrame::from_bytes(&wire)?.ok_or("extended frame missing")?;
            assert_eq!(consumed, total);
            assert_eq!(frame.command(), Command::FM_DATA);
            assert_eq!(frame.payload(), vec![0xA5; total - 4]);
            assert_eq!(wire.get(consumed..), Some([0xAA, 0xBB].as_slice()));
        }
        Ok(())
    }

    #[test]
    fn malformed_prefixes_are_errors_before_payload_allocation() -> TestResult {
        let _valid = MmdvmFrame::from_bytes(&[MMDVM_FRAME_START, 3, 0])?;
        for length in [1, 2] {
            let result = MmdvmFrame::from_bytes(&[MMDVM_FRAME_START, length]);
            assert!(
                matches!(result, Err(MmdvmError::InvalidLength { len }) if len == length),
                "{result:?}"
            );
        }
        let result = MmdvmFrame::from_bytes(&[0xFF, 0, 0]);
        assert!(
            matches!(result, Err(MmdvmError::InvalidStartByte { got: 0xFF })),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn owned_payload_extraction_reuses_the_callers_allocation() -> TestResult {
        let payload = vec![1, 2, 3];
        let allocation = payload.as_ptr();
        let frame = MmdvmFrame::with_payload(Command::DSTAR_DATA, payload)?;
        let extracted = frame.into_payload();
        assert_eq!(extracted.as_ptr(), allocation);
        Ok(())
    }
}
