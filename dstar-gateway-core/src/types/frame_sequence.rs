//! The numbers of the 21 voice frames in a superframe.

use checked_newtype::forward_formats;

/// The number of a voice frame in its superframe, 0 to 20.
///
/// Frame 0 has a synchronization pattern in place of slow data. The numbers
/// begin again every 21 frames, which last 420 ms.
/// [`FrameOrder`](super::FrameOrder) finds the gaps between received ones.
///
/// A packet marks the last frame of a stream with the bit `0x40` beside this
/// number (`xlxd/src/cdextraprotocol.cpp`, `EncodeDvLastFramePacket`). The bit
/// is not part of the value.
///
/// ```
/// use dstar_gateway_core::FrameSequence;
///
/// const LAST: FrameSequence = FrameSequence::new(20).unwrap();
/// assert_eq!(LAST.next(), FrameSequence::ZERO);
/// assert_eq!(FrameSequence::new(21), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameSequence(u8);

impl FrameSequence {
    /// The frame that begins a superframe.
    pub const ZERO: Self = Self(0);

    /// Takes a number, or returns `None` above 20.
    #[must_use]
    pub const fn new(number: u8) -> Option<Self> {
        if number <= 20 {
            Some(Self(number))
        } else {
            None
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The number of the next frame, which is 0 after 20.
    #[must_use]
    pub const fn next(self) -> Self {
        if self.0 == 20 {
            Self::ZERO
        } else {
            Self(self.0 + 1)
        }
    }
}

forward_formats!(FrameSequence, get: Display, Binary, Octal, LowerHex, UpperHex);

#[cfg(test)]
mod tests {
    use super::FrameSequence;

    #[test]
    fn a_superframe_has_the_numbers_0_to_20() {
        for number in 21..=u8::MAX {
            assert_eq!(
                FrameSequence::new(number),
                None,
                "{number} is no number of a frame"
            );
        }
        let mut sequence = FrameSequence::ZERO;
        for number in 0..=20 {
            assert_eq!(sequence.get(), number, "the numbers follow each other");
            sequence = sequence.next();
        }
        assert_eq!(
            sequence,
            FrameSequence::ZERO,
            "the next superframe begins with 0"
        );
    }
}
