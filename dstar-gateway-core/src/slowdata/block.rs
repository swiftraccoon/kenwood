//! Blocks of slow data.

use super::scrambler::{descramble, scramble};

/// What a block of slow data carries, by its type byte.
///
/// Reference: `ircDDBGateway/Common/DStarDefines.h:85-92`
/// (`SLOW_DATA_TYPE_GPS = 0x30`, `SLOW_DATA_TYPE_TEXT = 0x40`, etc.).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlowDataBlockKind {
    /// `0x3n`: `n` bytes of a GPS line.
    Gps,
    /// `0x4n`: part `n`, 0 through 3, of a text message.
    Text,
    /// `0x5n`: `n` bytes of the repeated header.
    Header,
    /// `0x66`: nothing; the sender fills the frames.
    Filler,
    /// `0x8n`: fast data.
    FastData1,
    /// `0x9n`: fast data.
    FastData2,
    /// `0xCn`: squelch code.
    Squelch,
    /// Any other type byte.
    Unknown {
        /// Its high nibble.
        high_nibble: u8,
    },
}

impl SlowDataBlockKind {
    /// The kind that a type byte stands for.
    #[must_use]
    pub const fn from_type_byte(byte: u8) -> Self {
        match (byte >> 4, byte & 0x0F) {
            (0x3, _) => Self::Gps,
            (0x4, _) => Self::Text,
            (0x5, _) => Self::Header,
            (0x6, 0x6) => Self::Filler,
            (0x8, _) => Self::FastData1,
            (0x9, _) => Self::FastData2,
            (0xC, _) => Self::Squelch,
            (high_nibble, _) => Self::Unknown { high_nibble },
        }
    }
}

/// One block of slow data: a type byte and five bytes of payload.
///
/// ```
/// use dstar_gateway_core::{SlowDataBlock, SlowDataBlockKind};
///
/// let block = SlowDataBlock::new(0x40, *b"HELLO");
/// let [first, second] = block.fragments();
/// assert_eq!(SlowDataBlock::from_fragments(first, second), block);
/// assert_eq!(block.kind(), SlowDataBlockKind::Text);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlowDataBlock {
    type_byte: u8,
    payload: [u8; Self::PAYLOAD_LEN],
}

impl SlowDataBlock {
    /// Bytes of payload in a block.
    pub const PAYLOAD_LEN: usize = 5;

    /// A block with this type byte and payload.
    #[must_use]
    pub const fn new(type_byte: u8, payload: [u8; Self::PAYLOAD_LEN]) -> Self {
        Self { type_byte, payload }
    }

    /// Reads the scrambled slow data of two voice frames.
    #[must_use]
    pub const fn from_fragments(first: [u8; 3], second: [u8; 3]) -> Self {
        let [type_byte, b0, b1] = descramble(first);
        let [b2, b3, b4] = descramble(second);
        Self::new(type_byte, [b0, b1, b2, b3, b4])
    }

    /// The scrambled slow data of the two voice frames that carry the block.
    ///
    /// The first belongs to a frame with an odd number, the second to the next
    /// one.
    #[must_use]
    pub const fn fragments(self) -> [[u8; 3]; 2] {
        let [b0, b1, b2, b3, b4] = self.payload;
        [scramble([self.type_byte, b0, b1]), scramble([b2, b3, b4])]
    }

    /// The type byte.
    #[must_use]
    pub const fn type_byte(self) -> u8 {
        self.type_byte
    }

    /// What the block carries.
    #[must_use]
    pub const fn kind(self) -> SlowDataBlockKind {
        SlowDataBlockKind::from_type_byte(self.type_byte)
    }

    /// The payload, including bytes that the type byte does not count.
    #[must_use]
    pub const fn payload(self) -> [u8; Self::PAYLOAD_LEN] {
        self.payload
    }

    /// The low nibble of the type byte: a length or the number of a part.
    pub(super) const fn count(self) -> u8 {
        self.type_byte & 0x0F
    }

    /// The payload that the type byte counts, 1 through 5 bytes.
    ///
    /// Any other count stands for the whole payload, as
    /// `ircDDBGateway/Common/APRSCollector.cpp` always reads it.
    pub(super) fn counted_payload(&self) -> &[u8] {
        match usize::from(self.count()) {
            0 => &self.payload,
            count => self.payload.get(..count).unwrap_or(&self.payload),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SlowDataBlock, SlowDataBlockKind};

    #[test]
    fn the_type_byte_names_the_kind() {
        for (byte, kind) in [
            (0x3A, SlowDataBlockKind::Gps),
            (0x4F, SlowDataBlockKind::Text),
            (0x52, SlowDataBlockKind::Header),
            (0x66, SlowDataBlockKind::Filler),
            (0x83, SlowDataBlockKind::FastData1),
            (0x92, SlowDataBlockKind::FastData2),
            (0xC5, SlowDataBlockKind::Squelch),
            (0x65, SlowDataBlockKind::Unknown { high_nibble: 0x6 }),
            (0xA5, SlowDataBlockKind::Unknown { high_nibble: 0xA }),
        ] {
            assert_eq!(
                SlowDataBlockKind::from_type_byte(byte),
                kind,
                "type byte {byte:#04X}"
            );
        }
    }

    #[test]
    fn fragments_are_scrambled_halves() {
        let block = SlowDataBlock::new(0x40, *b"Hi   ");
        assert_eq!(
            block.fragments(),
            [[0x30, 0x07, 0xFA], [0x50, 0x6F, 0xB3]],
            "each half is combined with 70 4F 93"
        );
    }

    #[test]
    fn a_count_outside_one_through_five_covers_the_whole_payload() {
        for (type_byte, expected) in [
            (0x31, b"A".as_slice()),
            (0x34, b"ABCD"),
            (0x35, b"ABCDE"),
            (0x30, b"ABCDE"),
            (0x36, b"ABCDE"),
            (0x3F, b"ABCDE"),
        ] {
            assert_eq!(
                SlowDataBlock::new(type_byte, *b"ABCDE").counted_payload(),
                expected,
                "type byte {type_byte:#04X}"
            );
        }
    }
}
