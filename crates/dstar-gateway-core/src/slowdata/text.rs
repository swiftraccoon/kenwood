//! Text messages in slow data.

use std::fmt;
use std::str::FromStr;

use crate::types::wire_text::{debug_field, padded, trimmed_printable_ascii, write_field};
use crate::types::{TextFieldError, WireTextError};

use super::block::SlowDataBlock;

/// The text message of a transmission: 20 bytes, filled up with spaces.
///
/// [`str::parse`] checks a text that is to be sent. A received message comes
/// from [`Self::from_wire_bytes`] and keeps all its bytes, whether they are
/// text or not.
///
/// `Display` writes the text without the spaces at its end, or every byte in
/// hexadecimal if the message is no text.
///
/// ```
/// use dstar_gateway_core::SlowDataTextMessage;
///
/// let message: SlowDataTextMessage = "CQ TEST".parse()?;
/// assert_eq!(message.as_bytes(), b"CQ TEST             ");
/// assert_eq!(message.text(), Ok("CQ TEST"));
/// # Ok::<(), dstar_gateway_core::TextFieldError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlowDataTextMessage([u8; Self::LEN]);

impl SlowDataTextMessage {
    /// Bytes in a message: four parts of five bytes.
    pub const LEN: usize = 20;

    /// The message as it was received.
    #[must_use]
    pub const fn from_wire_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(bytes)
    }

    /// The message as it is sent.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// The text without the spaces at its end.
    ///
    /// # Errors
    ///
    /// [`WireTextError`] for the first byte that is not printable ASCII. Only a
    /// received message can have one.
    pub fn text(&self) -> Result<&str, WireTextError> {
        trimmed_printable_ascii(&self.0)
    }

    /// The four blocks that carry the message. Received bytes go out as they
    /// came in.
    ///
    /// Reference: `ircDDBGateway/Common/SlowDataEncoder.cpp`.
    #[must_use]
    pub const fn blocks(self) -> [SlowDataBlock; 4] {
        let [a0, a1, a2, a3, a4, rest @ ..] = self.0;
        let [b0, b1, b2, b3, b4, rest @ ..] = rest;
        let [c0, c1, c2, c3, c4, last @ ..] = rest;
        [
            SlowDataBlock::new(0x40, [a0, a1, a2, a3, a4]),
            SlowDataBlock::new(0x41, [b0, b1, b2, b3, b4]),
            SlowDataBlock::new(0x42, [c0, c1, c2, c3, c4]),
            SlowDataBlock::new(0x43, last),
        ]
    }
}

/// Collects the four parts of one message after the other.
#[derive(Debug, Clone)]
pub(super) struct TextParts {
    bytes: [u8; SlowDataTextMessage::LEN],
    /// Bit `n` is set when part `n` has arrived.
    received: u8,
}

impl TextParts {
    const ALL: u8 = 0b1111;

    pub(super) const fn new() -> Self {
        Self {
            bytes: [b' '; SlowDataTextMessage::LEN],
            received: 0,
        }
    }

    /// Stores a part and returns the message that it completes.
    ///
    /// Parts may come in any order, and a repeated part replaces the earlier
    /// one. Returns the block itself if its number is above 3.
    pub(super) fn push(
        &mut self,
        block: SlowDataBlock,
    ) -> Result<Option<SlowDataTextMessage>, SlowDataBlock> {
        let (parts, _) = self.bytes.as_chunks_mut::<{ SlowDataBlock::PAYLOAD_LEN }>();
        let Some(part) = parts.get_mut(usize::from(block.count())) else {
            return Err(block);
        };
        *part = block.payload();
        self.received |= 1 << block.count();
        if self.received != Self::ALL {
            return Ok(None);
        }
        let message = SlowDataTextMessage(self.bytes);
        *self = Self::new();
        Ok(Some(message))
    }
}

/// Reads up to 20 characters of printable ASCII. Spaces at the end do not
/// count. An empty text is a message of 20 spaces.
///
/// # Errors
///
/// [`TextFieldError::TooLong`] for more characters, and
/// [`TextFieldError::NonPrintable`] for the first that is not printable ASCII.
impl FromStr for SlowDataTextMessage {
    type Err = TextFieldError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        padded(text).map(Self)
    }
}

impl fmt::Display for SlowDataTextMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_field(&self.0, formatter)
    }
}

impl fmt::Debug for SlowDataTextMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        debug_field("SlowDataTextMessage", &self.0, formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn text_fills_the_message_up_with_spaces() -> TestResult {
        for (text, bytes) in [
            (" A B", b" A B                "),
            ("", b"                    "),
            ("a text of 20 letters", b"a text of 20 letters"),
        ] {
            let message: SlowDataTextMessage = text.parse()?;
            assert_eq!(message.as_bytes(), bytes, "{text:?}");
            assert_eq!(message.text(), Ok(text), "{text:?}");
            let debug = format!("SlowDataTextMessage({text:?})");
            assert_eq!(format!("{message:?}"), debug, "debug form");
        }
        Ok(())
    }

    #[test]
    fn text_that_does_not_fit_tells_why() {
        for (text, error) in [
            (
                "123456789012345678901",
                TextFieldError::TooLong { got: 21, max: 20 },
            ),
            (
                "A\nB",
                TextFieldError::NonPrintable {
                    offset: 1,
                    byte: b'\n',
                },
            ),
            (
                "A\u{e9}",
                TextFieldError::NonPrintable {
                    offset: 1,
                    byte: 0xC3,
                },
            ),
        ] {
            assert_eq!(text.parse::<SlowDataTextMessage>(), Err(error), "{text:?}");
        }
    }

    #[test]
    fn a_received_message_keeps_bytes_that_are_no_text() {
        let bytes = *b"CQ\xFFTEST             ";
        let message = SlowDataTextMessage::from_wire_bytes(bytes);
        assert_eq!(message.as_bytes(), &bytes, "the bytes");
        assert_eq!(
            message.text(),
            Err(WireTextError {
                index: 2,
                byte: 0xFF,
            }),
            "text"
        );
    }

    /// Store parts and return the messages that they complete.
    fn messages(parts: &mut TextParts, blocks: &[(u8, &[u8; 5])]) -> Vec<SlowDataTextMessage> {
        blocks
            .iter()
            .filter_map(|&(number, payload)| {
                parts
                    .push(SlowDataBlock::new(0x40 | number, *payload))
                    .ok()
                    .flatten()
            })
            .collect()
    }

    #[test]
    fn four_parts_in_any_order_make_a_message() {
        let mut parts = TextParts::new();
        assert_eq!(
            messages(
                &mut parts,
                &[(2, b"CCCCC"), (0, b"AAAAA"), (3, b"DDDDD"), (1, b"BBBBB")]
            ),
            [SlowDataTextMessage(*b"AAAAABBBBBCCCCCDDDDD")],
            "the number gives the place"
        );
    }

    #[test]
    fn a_complete_message_starts_the_next_one() {
        let mut parts = TextParts::new();
        let first = [(0, b"Hello"), (1, b" worl"), (2, b"d    "), (3, b"     ")];
        assert_eq!(
            messages(&mut parts, &first).len(),
            1,
            "the message is complete once"
        );
        assert_eq!(
            messages(&mut parts, &[(3, b"12345")]),
            [],
            "parts of the message before do not count"
        );
    }

    #[test]
    fn numbers_above_three_are_no_part_of_a_message() {
        let mut parts = TextParts::new();
        for number in 4..=0x0F {
            let block = SlowDataBlock::new(0x40 | number, *b"XXXXX");
            assert_eq!(parts.push(block), Err(block), "number {number}");
        }
    }
}
