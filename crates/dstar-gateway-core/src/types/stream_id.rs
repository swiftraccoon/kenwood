//! The numbers of voice streams.

use std::fmt;
use std::num::NonZeroU16;

use checked_newtype::forward_formats;

/// The number that all packets of one transmission share, 1 to 65535.
///
/// 0 stands for no stream. `Display` writes four hexadecimal digits, such as
/// `0x1234`.
///
/// ```
/// use dstar_gateway_core::StreamId;
///
/// const STREAM: StreamId = StreamId::new(0x1234).unwrap();
/// assert_eq!(STREAM.to_string(), "0x1234");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "stream-id")]
#[doc(alias = "voice-stream-id")]
pub struct StreamId(NonZeroU16);

impl StreamId {
    /// Takes a number, or returns `None` for 0.
    #[must_use]
    pub const fn new(number: u16) -> Option<Self> {
        match NonZeroU16::new(number) {
            Some(number) => Some(Self(number)),
            None => None,
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// Takes a random number and turns 0 into 1.
    ///
    /// Nothing checks here whether another stream has the same number.
    #[must_use]
    pub const fn from_seed(seed: u16) -> Self {
        match NonZeroU16::new(seed) {
            Some(number) => Self(number),
            None => Self(NonZeroU16::MIN),
        }
    }
}

impl fmt::Display for StreamId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "0x{:04X}", self.0)
    }
}

forward_formats!(StreamId, get: Binary, Octal, LowerHex, UpperHex);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_number_but_0_is_a_stream() {
        assert_eq!(StreamId::new(0), None, "0");
        for number in [1, 0x00AB, u16::MAX] {
            assert_eq!(
                StreamId::new(number).map(StreamId::get),
                Some(number),
                "{number}"
            );
        }
    }

    #[test]
    fn a_stream_displays_four_hexadecimal_digits() {
        let shown = StreamId::from_seed(0x00AB).to_string();
        assert_eq!(shown, "0x00AB", "leading zeros stay");
    }

    #[test]
    fn a_random_number_is_a_stream_whatever_it_is() {
        for (seed, number) in [(0, 1), (1, 1), (0x1234, 0x1234), (u16::MAX, u16::MAX)] {
            assert_eq!(StreamId::from_seed(seed).get(), number, "{seed}");
        }
    }
}
