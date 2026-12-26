//! A stand-in for the signal processor. It takes every command and does nothing
//! with it, except for packets: it hands those over that the radio receives,
//! and sends those that the main unit gives it. Its own program does not run.
//!
//! The two processors exchange commands and reports in a memory that they
//! share. Packets lie in two rings in the memory of the main unit, one for each
//! direction.

use std::collections::VecDeque;

use super::time::{COUNTS_PER_MILLISECOND, COUNTS_PER_SECOND};

/// Shared memory word through which the unit gives the signal processor a
/// command. Its data follow the word.
pub(super) const COMMAND_WORD: u32 = 0x8000_0000;
/// Shared memory word through which the signal processor reports something. Its
/// data follow the word.
pub(super) const REPORT_WORD: u32 = 0x8000_0080;
/// Bit of both words: the other side has not taken the message yet.
const UNREAD: u32 = 0x80;
/// Shared memory half word with the bytes that are free in the ring for packets
/// to send.
pub(super) const ROOM: u32 = 0x8000_0754;
/// The ring for packets to send.
pub(super) const OUTGOING: u32 = 0xC3D8_0000;
/// The ring for packets that were received.
pub(super) const INCOMING: u32 = 0xC3D8_1000;
/// Bytes of each ring.
pub(super) const RING_BYTES: u16 = 0x1000;

/// A command with the first bytes of its data.
pub(super) type Command = [u8; 8];

/// From the first packet that waits until the transmitter is keyed.
pub(super) const CHANNEL_COUNTS: u64 = 100 * COUNTS_PER_MILLISECOND;
/// From a report that the unit has not taken until the next attempt.
pub(super) const REPORT_COUNTS: u64 = COUNTS_PER_MILLISECOND / 20;
/// Bits per second on the air.
const BIT_RATE: u64 = 1_200;
/// Bytes that a packet has on the air besides its own: two flags and the
/// checksum.
const EXTRA_BYTES: u64 = 4;

/// Where a packet lies in a ring. One that reaches the end goes on at the
/// start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    start: u16,
    length: u16,
}

impl Place {
    /// The offset in the ring and the length of the two pieces of the packet.
    /// The second is empty unless the packet reaches the end.
    pub(super) fn pieces(self) -> [(u16, u16); 2] {
        let first = self.length.min(RING_BYTES - self.start);
        [(self.start, first), (0, self.length - first)]
    }
}

/// What the signal processor reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    /// It has started.
    Started,
    /// It has taken a packet to send, and has room for the next one.
    PacketTaken,
    /// It begins to send packets, or it has sent them all.
    Sending(bool),
    /// A packet was received.
    Received(Place),
}

impl Report {
    /// Kind, code and data of the message.
    fn parts(self) -> (u8, u8, Vec<u8>) {
        match self {
            Self::Started => (0, 0x80, vec![0]),
            Self::PacketTaken => (0, 0x92, vec![2, 0]),
            Self::Sending(sending) => (2, 0x91, vec![sending.into()]),
            Self::Received(Place { start, length }) => {
                (3, 0x91, [start, length].map(u16::to_le_bytes).concat())
            }
        }
    }
}

/// The signal processor.
#[derive(Debug, Default)]
pub(super) struct SignalProcessor {
    /// It has started, and receives packets.
    has_started: bool,
    /// How many reports the unit was given.
    count: u8,
    /// Reports that the unit has not been given yet.
    reports: VecDeque<Report>,
    /// Packets to send. The first is on the air, or waits for the channel.
    outgoing: VecDeque<Vec<u8>>,
    /// Packets that were sent.
    sent: Vec<Vec<u8>>,
    /// Where the next packet that is received goes.
    next_place: u16,
}

/// Time that a packet takes on the air.
fn air_counts(packet: &[u8]) -> u64 {
    let bytes = u64::try_from(packet.len()).unwrap_or_default() + EXTRA_BYTES;
    bytes * 8 * COUNTS_PER_SECOND / BIT_RATE
}

impl SignalProcessor {
    /// Whether the other side has not taken the message at a word yet.
    pub(super) const fn is_unread(word: u32) -> bool {
        word & UNREAD != 0
    }

    /// The word of a command after the signal processor has taken it.
    pub(super) const fn taken(command: u32) -> u32 {
        command & !UNREAD
    }

    /// The packet that the unit wants to send, if this is what a command asks
    /// for.
    pub(super) fn packet_to_send(command: Command) -> Option<Place> {
        const PACKET: u32 = 2;
        const SEND: u8 = 0x11;
        let [kind, SEND, _count, 4, s0, s1, l0, l1] = command else {
            return None;
        };
        (Self::taken(kind.into()) == PACKET).then(|| Place {
            start: u16::from_le_bytes([s0, s1]) % RING_BYTES,
            length: u16::from_le_bytes([l0, l1]).min(RING_BYTES),
        })
    }

    /// Start, and report that.
    pub(super) fn start(&mut self) {
        self.has_started = true;
        self.reports.push_back(Report::Started);
    }

    /// Whether there is something to report.
    pub(super) fn has_reports(&self) -> bool {
        !self.reports.is_empty()
    }

    /// The next report as the unit gets it: the word and its data.
    pub(super) fn next_report(&mut self) -> Option<Vec<u8>> {
        let (kind, code, data) = self.reports.pop_front()?.parts();
        self.count = self.count.wrapping_add(1);
        let word = u32::from(kind) | UNREAD;
        let [kind, ..] = word.to_le_bytes();
        let length = u8::try_from(data.len()).ok()?;
        Some([&[kind, code, self.count, length], data.as_slice()].concat())
    }

    /// Take a packet from the unit. The result tells whether it is the only
    /// one, for which the channel has to be free first.
    pub(super) fn take(&mut self, packet: Vec<u8>) -> bool {
        self.reports.push_back(Report::PacketTaken);
        self.outgoing.push_back(packet);
        self.outgoing.len() == 1
    }

    /// Key the transmitter. Gives the time that the first packet takes.
    pub(super) fn begin(&mut self) -> Option<u64> {
        let counts = self.outgoing.front().map(|packet| air_counts(packet))?;
        self.reports.push_back(Report::Sending(true));
        Some(counts)
    }

    /// The first packet is out. Gives the time that the next one takes. After
    /// the last one the transmission ends.
    pub(super) fn finish(&mut self) -> Option<u64> {
        self.sent.extend(self.outgoing.pop_front());
        let next = self.outgoing.front().map(|packet| air_counts(packet));
        if next.is_none() {
            self.reports.push_back(Report::Sending(false));
        }
        next
    }

    /// Take the packets that were sent since the last call.
    pub(super) fn take_sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.sent)
    }

    /// Receive a packet of this length. Gives the place for it. Before the start
    /// there is none, and the packet is lost.
    pub(super) fn receive(&mut self, length: u16) -> Option<Place> {
        if !self.has_started {
            return None;
        }
        let place = Place {
            start: self.next_place,
            length: length.min(RING_BYTES),
        };
        self.next_place = (place.start + place.length) % RING_BYTES;
        self.reports.push_back(Report::Received(place));
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_counted_and_come_in_order() {
        let mut processor = SignalProcessor::default();
        assert_eq!(processor.receive(1), None, "it has not started");
        assert!(!processor.has_reports(), "nothing yet");
        assert_eq!(processor.next_report(), None, "nothing yet");
        processor.start();
        let pieces = processor.receive(0x0123).map(Place::pieces);
        assert_eq!(pieces, Some([(0, 0x0123), (0, 0)]), "at the start");
        assert!(processor.has_reports(), "two");
        let started = [0x80, 0x80, 1, 1, 0];
        assert_eq!(processor.next_report().as_deref(), Some(&started[..]), "1");
        let received = [0x83, 0x91, 2, 4, 0, 0, 0x23, 0x01];
        assert_eq!(processor.next_report().as_deref(), Some(&received[..]), "2");
        assert!(!processor.has_reports(), "all given");
    }

    #[test]
    fn a_word_is_unread_until_the_other_side_takes_it() {
        assert!(SignalProcessor::is_unread(0x0102_0383), "given");
        assert_eq!(SignalProcessor::taken(0x0102_0383), 0x0102_0303, "taken");
        assert!(!SignalProcessor::is_unread(0x0102_0303), "taken");
    }

    #[test]
    fn one_command_sends_a_packet() {
        let packet = |command| SignalProcessor::packet_to_send(command).map(Place::pieces);
        let send = [0x82, 0x11, 9, 4, 0xF0, 0x0F, 0x20, 0x00];
        assert_eq!(packet(send), Some([(0x0FF0, 0x10), (0, 0x10)]), "around");
        for (index, value) in [(0, 0x81), (1, 0x10), (3, 3)] {
            let mut other = send;
            if let Some(byte) = other.get_mut(index) {
                *byte = value;
            }
            assert_eq!(packet(other), None, "another command: {other:02x?}");
        }
        // After a packet that ended with the ring, the unit counts on.
        let end = [0x82, 0x11, 9, 4, 0x00, 0x10, 0x20, 0x00];
        assert_eq!(packet(end), Some([(0, 0x20), (0, 0)]), "the start");
        let long = [0x82, 0x11, 9, 4, 0x01, 0x00, 0x01, 0x10];
        assert_eq!(packet(long), Some([(1, 0x0FFF), (0, 1)]), "one ring");
    }

    #[test]
    fn packets_are_sent_one_after_the_other() {
        // Twelve bytes with flags and checksum are 96 bits, or 80 ms.
        const PACKET_COUNTS: u64 = 80 * COUNTS_PER_MILLISECOND;
        let mut processor = SignalProcessor::default();
        assert_eq!(processor.begin(), None, "nothing to send");
        assert!(processor.take(vec![1; 8]), "it has to wait for the channel");
        assert!(!processor.take(vec![2; 20]), "it waits for the first one");
        assert_eq!(processor.begin(), Some(PACKET_COUNTS), "the first");
        assert_eq!(processor.take_sent(), Vec::<Vec<u8>>::new(), "on the air");
        assert_eq!(processor.finish(), Some(2 * PACKET_COUNTS), "the second");
        assert_eq!(processor.finish(), None, "the end");
        assert_eq!(processor.take_sent(), [vec![1; 8], vec![2; 20]], "both");
        assert_eq!(processor.take_sent(), Vec::<Vec<u8>>::new(), "only once");
        assert!(processor.take(vec![3]), "a new transmission");
        let codes: Vec<_> = std::iter::from_fn(|| processor.next_report())
            .map(|report| report.get(1..2).map(<[u8]>::to_vec))
            .collect();
        let expected = [0x92, 0x92, 0x91, 0x91, 0x92].map(|code| Some(vec![code]));
        assert_eq!(codes, expected, "taken twice, on, off, taken");
    }

    #[test]
    fn received_packets_go_around_the_ring() {
        let mut processor = SignalProcessor::default();
        processor.start();
        for (length, expected, what) in [
            (4_000, [(0, 4_000), (0, 0)], "at the start"),
            (100, [(4_000, 96), (0, 4)], "over the end"),
            (4_096, [(4, 4_092), (0, 4)], "the whole ring"),
            (u16::MAX, [(4, 4_092), (0, 4)], "never more"),
        ] {
            let pieces = processor.receive(length).map(Place::pieces);
            assert_eq!(pieces, Some(expected), "{what}");
        }
    }
}
