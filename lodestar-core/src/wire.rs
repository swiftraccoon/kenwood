//! Numbers of a transmission and of its frames, checked.
//!
//! A call from Swift with a number that does not fit throws an internal error
//! of the bindings. It is no case of the errors of this crate.

use checked_newtype::{checked_integer_traits, forward_formats};
use dstar_gateway_core::{FrameSequence, StreamId};

/// Number that all frames of one transmission carry, from 1 to 65535.
///
/// In Swift it is a `UInt16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceStreamId(StreamId);

impl VoiceStreamId {
    /// Check a number.
    ///
    /// # Errors
    ///
    /// [`WireValueError::ZeroStreamId`] for 0.
    pub fn new(raw: u16) -> Result<Self, WireValueError> {
        StreamId::new(raw)
            .map(Self)
            .ok_or(WireValueError::ZeroStreamId)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    pub(crate) const fn core(self) -> StreamId {
        self.0
    }
}

checked_integer_traits!(VoiceStreamId, u16, get, WireValueError);
forward_formats!(VoiceStreamId, get: Display);

uniffi::custom_type!(VoiceStreamId, u16, {
    lower: |value| value.get(),
    try_lift: |raw| Ok(VoiceStreamId::new(raw)?),
});

/// Place of a voice frame in its group of 21, from 0 to 20.
///
/// In Swift it is a `UInt8`. The bits that mark a header or the end of a
/// transmission do not belong to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoiceSequence(FrameSequence);

impl VoiceSequence {
    /// The first frame of a group, which carries the sync pattern.
    pub const ZERO: Self = Self(FrameSequence::ZERO);

    /// Check a place.
    ///
    /// # Errors
    ///
    /// [`WireValueError::InvalidSequence`] above 20.
    pub fn new(raw: u8) -> Result<Self, WireValueError> {
        FrameSequence::new(raw)
            .map(Self)
            .ok_or(WireValueError::InvalidSequence { raw })
    }

    /// The place.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0.get()
    }

    /// The place of the following frame. After 20 comes 0.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.next())
    }

    pub(crate) const fn core(self) -> FrameSequence {
        self.0
    }
}

checked_integer_traits!(VoiceSequence, u8, get, WireValueError);
forward_formats!(VoiceSequence, get: Display);

uniffi::custom_type!(VoiceSequence, u8, {
    lower: |value| value.get(),
    try_lift: |raw| Ok(VoiceSequence::new(raw)?),
});

/// A number that no voice frame can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WireValueError {
    /// The number of a transmission is 0.
    #[error("voice stream identifier must be nonzero")]
    ZeroStreamId,
    /// The place of a frame is above 20.
    #[error("voice sequence {raw} is outside 0..=20")]
    InvalidSequence {
        /// The place that was passed.
        raw: u8,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swift_can_pass_only_valid_numbers() -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            <VoiceStreamId as uniffi::Lift<crate::UniFfiTag>>::try_lift(0).is_err(),
            "0 is no number of a transmission"
        );
        for raw in [21, 0x40, 0x80, 255] {
            assert!(
                <VoiceSequence as uniffi::Lift<crate::UniFfiTag>>::try_lift(raw).is_err(),
                "{raw} is no place of a frame"
            );
        }
        assert_eq!(VoiceStreamId::new(u16::MAX)?.get(), u16::MAX);
        assert_eq!(VoiceSequence::new(20)?.next(), VoiceSequence::ZERO);
        let value = VoiceSequence::new(20)?;
        assert_eq!(
            format!("{value} {value:b} {value:o} {value:x} {value:X}"),
            "20 10100 24 14 14"
        );
        Ok(())
    }
}
