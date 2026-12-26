//! The serial line between the main unit and the operation panel: messages
//! with a header, each between two marks.

/// Mark before a message.
const HEAD: &[u8; 4] = b"Head";
/// Mark after a message.
const TAIL: &[u8; 4] = b"Tail";
/// Bytes of the header: source, destination, kind, sequence number, length.
const HEADER_BYTES: usize = 12;
/// Longest data that the length in the header can tell.
const MAX_DATA_BYTES: usize = u16::MAX as usize;

/// One message on the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Message {
    /// Part of the radio that sends it. Bit 7 marks the parts of the panel.
    pub(super) source: u16,
    /// Part of the radio that gets it.
    pub(super) destination: u16,
    /// What the message is about.
    pub(super) kind: u32,
    /// Its data.
    pub(super) data: Vec<u8>,
}

impl Message {
    /// A message from one part of the radio to another. Data that the length
    /// in the header cannot tell are cut.
    pub(super) fn new(source: u16, destination: u16, kind: u32, data: &[u8]) -> Self {
        Self {
            source,
            destination,
            kind,
            data: data.iter().copied().take(MAX_DATA_BYTES).collect(),
        }
    }

    /// The bytes on the line.
    pub(super) fn to_bytes(&self, sequence: u16) -> Vec<u8> {
        let length = u16::try_from(self.data.len()).unwrap_or(u16::MAX);
        [
            HEAD,
            &self.source.to_le_bytes()[..],
            &self.destination.to_le_bytes()[..],
            &self.kind.to_le_bytes()[..],
            &sequence.to_le_bytes()[..],
            &length.to_le_bytes()[..],
            &self.data,
            TAIL,
        ]
        .concat()
    }
}

/// Finds the messages in the bytes that the unit sends.
#[derive(Debug, Default)]
pub(super) struct Receiver {
    bytes: Vec<u8>,
}

impl Receiver {
    /// Take bytes from the line.
    pub(super) fn extend(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// The next whole message. Bytes before its first mark are dropped.
    pub(super) fn next_message(&mut self) -> Option<Message> {
        self.next_message_and_bytes()
            .map(|(message, _bytes)| message)
    }

    /// The next whole message and the bytes on the line that carry it. Bytes
    /// before its first mark are dropped.
    pub(super) fn next_message_and_bytes(&mut self) -> Option<(Message, Vec<u8>)> {
        let start = self
            .bytes
            .windows(HEAD.len())
            .position(|window| window == HEAD)?;
        let header_start = start + HEAD.len();
        let data_start = header_start + HEADER_BYTES;
        let [s0, s1, d0, d1, k0, k1, k2, k3, _, _, l0, l1] =
            *self.bytes.get(header_start..)?.first_chunk()?;
        let data_end = data_start + usize::from(u16::from_le_bytes([l0, l1]));
        let end = data_end + TAIL.len();
        if self.bytes.len() < end {
            return None;
        }
        let message = Message {
            source: u16::from_le_bytes([s0, s1]),
            destination: u16::from_le_bytes([d0, d1]),
            kind: u32::from_le_bytes([k0, k1, k2, k3]),
            data: self.bytes.get(data_start..data_end)?.to_vec(),
        };
        let bytes = self.bytes.get(start..end)?.to_vec();
        drop(self.bytes.drain(..end));
        Some((message, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Message {
        Message::new(0x81, 0x01, 0x0010_0403, &[1, 2, 3])
    }

    #[test]
    fn a_message_has_its_marks_and_header() {
        assert_eq!(
            message().to_bytes(0x0102),
            b"Head\x81\x00\x01\x00\x03\x04\x10\x00\x02\x01\x03\x00\x01\x02\x03Tail",
            "the bytes on the line"
        );
        let long = Message::new(0, 0, 0, &vec![0; MAX_DATA_BYTES + 1]);
        assert_eq!(long.data.len(), MAX_DATA_BYTES, "too long to send");
    }

    #[test]
    fn messages_are_found_in_any_pieces() {
        let bytes = [
            &b"noise"[..],
            &message().to_bytes(1),
            &message().to_bytes(2),
        ]
        .concat();
        let mut receiver = Receiver::default();
        let mut found = 0;
        for byte in bytes {
            receiver.extend(&[byte]);
            while let Some(received) = receiver.next_message() {
                assert_eq!(received, message(), "unchanged");
                found += 1;
            }
        }
        assert_eq!(found, 2, "both");
        assert_eq!(receiver.next_message(), None, "no more");
    }
}
