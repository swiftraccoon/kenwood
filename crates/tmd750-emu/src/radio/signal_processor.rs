//! A stand-in for the signal processor. It takes every command and does nothing
//! with it, except for packets and D-STAR calls. It hands over the packets that
//! the radio receives, and sends those that the main unit gives it. During a
//! D-STAR call of the radio it hands over the header and the voice, which is
//! silence. A D-STAR call from a computer it plays without a sound: it hands
//! over the header and the texts that it finds, and asks for one frame after
//! the other. Its own program does not run.
//!
//! The two processors exchange commands and reports in a memory that they
//! share, and there lie the parts of a call too. Packets lie in two rings in
//! the memory of the main unit, one for each direction.

use std::collections::VecDeque;

use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, DSTAR_SYNC_BYTES, DstarHeader, ENCODED_LEN as HEADER_BYTES, FrameSequence,
    SlowData, SlowDataCollector, SlowDataTextMessage, VoiceFrame,
};
use kenwood_tmd750::types::Band;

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
/// Shared memory with the header of the call that the unit wants to begin. It
/// has no checksum yet.
pub(super) const CALL_TO_SEND: u32 = 0x8000_0644;
/// Shared memory for the header that the signal processor hands over.
const HEADER: u32 = 0x8000_0758;
/// Shared memory for the voice frame that the signal processor hands over.
const VOICE: u32 = 0x8000_0781;
/// Shared memory with the header of a call from a computer, as that sent it.
pub(super) const HEADER_TO_PLAY: u32 = 0x8000_0D38;
/// Shared memory with the next voice frame of that call.
pub(super) const VOICE_TO_PLAY: u32 = 0x8000_0D61;
/// Shared memory for a header that band A has received.
pub(super) const HEARD_HEADER: u32 = 0x8000_0C10;
/// Shared memory for a text that band A has received.
const HEARD_TEXT: u32 = 0x8000_0C39;
/// From the shared memory of band A to that of band B.
const BAND_BYTES: u32 = 0x400;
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
/// From one part of a D-STAR call to the next: as long as the voice of a frame.
pub(super) const FRAME_COUNTS: u64 = 20 * COUNTS_PER_MILLISECOND;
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

/// What the unit orders with a command. These are all orders that this stand-in
/// carries out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// Send the packet at this place.
    SendPacket(Place),
    /// Begin a D-STAR call with the header at [`CALL_TO_SEND`].
    BeginCall,
    /// End that call.
    EndCall,
    /// Play the header at [`HEADER_TO_PLAY`] in this band. With it begins a call
    /// from a computer.
    PlayHeader(Band),
    /// Play the voice frame at [`VOICE_TO_PLAY`].
    PlayVoice(Band),
    /// Play the end of that call.
    PlayEnd(Band),
}

impl Order {
    /// The order in a command, if there is one.
    pub(super) fn of(command: Command) -> Option<Self> {
        let [kind, code, _count, length, data @ ..] = command;
        match (SignalProcessor::taken(kind.into()), code, length, data) {
            (2, 0x04, 1, [1, ..]) => Some(Self::BeginCall),
            (2, 0x11, 4, [s0, s1, l0, l1]) => Some(Self::SendPacket(Place {
                start: u16::from_le_bytes([s0, s1]) % RING_BYTES,
                length: u16::from_le_bytes([l0, l1]).min(RING_BYTES),
            })),
            (2, 0x22, 0, _) => Some(Self::EndCall),
            (4, 0x21, 1, [part, ..]) => Self::play(Band::A, part),
            (5, 0x21, 1, [part, ..]) => Self::play(Band::B, part),
            _ => None,
        }
    }

    /// The order to play this part of a call from a computer.
    const fn play(band: Band, part: u8) -> Option<Self> {
        match part {
            0 => Some(Self::PlayHeader(band)),
            1 => Some(Self::PlayVoice(band)),
            2 => Some(Self::PlayEnd(band)),
            _ => None,
        }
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
    /// The header of the D-STAR call is there.
    Header,
    /// The next voice frame of the D-STAR call is there.
    Voice,
    /// The D-STAR call has ended.
    CallEnded,
    /// The header of a call from a computer has been played, and is there.
    HeaderPlayed(Band),
    /// A text in the call that is played is there.
    TextPlayed(Band),
    /// A voice frame has been played, and the next part can come.
    VoicePlayed(Band),
    /// The end has been played.
    EndPlayed(Band),
}

/// Kind of the messages about the receiver of a band.
const fn receiver(band: Band) -> u8 {
    match band {
        Band::A => 4,
        Band::B => 5,
    }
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
            Self::Header => (2, 0xA3, vec![0]),
            Self::Voice => (2, 0xA3, vec![1]),
            Self::CallEnded => (2, 0xA2, Vec::new()),
            Self::HeaderPlayed(band) => (receiver(band), 0xA4, vec![0]),
            Self::TextPlayed(band) => (receiver(band), 0xA4, vec![3]),
            Self::VoicePlayed(band) => (receiver(band), 0xAE, Vec::new()),
            Self::EndPlayed(band) => (receiver(band), 0xA1, Vec::new()),
        }
    }
}

/// What comes next in a D-STAR call of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallPart {
    Header(DstarHeader),
    Voice(FrameSequence),
    End,
}

/// Part of a D-STAR call from a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Playback {
    /// The header, as the computer sent it.
    Header([u8; HEADER_BYTES]),
    Voice(VoiceFrame),
    End,
}

/// Reads the texts in the voice frames of a call.
#[derive(Debug, Default)]
struct TextReader {
    slow_data: SlowDataCollector,
    /// Number of the next frame, as soon as one with the mark of number 0 has
    /// come.
    next: Option<FrameSequence>,
}

impl TextReader {
    /// Read the next frame, and give the text that it completes.
    fn read(&mut self, frame: VoiceFrame) -> Option<SlowDataTextMessage> {
        let number = match frame.slow_data {
            DSTAR_SYNC_BYTES => FrameSequence::ZERO,
            _ => self.next?,
        };
        self.next = Some(number.next());
        let found = self.slow_data.push(number, frame.slow_data);
        found.into_iter().find_map(|found| match found {
            Ok(SlowData::Text(text)) => Some(text),
            _ => None,
        })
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
    /// What comes next in the D-STAR call, while there is one.
    call: Option<CallPart>,
    /// The part of a call from a computer that is played now, and its band.
    playback: Option<(Band, Playback)>,
    /// The texts in that call.
    texts: TextReader,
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

    /// Begin a D-STAR call of the radio.
    pub(super) const fn begin_call(&mut self, header: DstarHeader) {
        self.call = Some(CallPart::Header(header));
    }

    /// Let the next part of the D-STAR call be its end. Without a call this does
    /// nothing.
    pub(super) const fn end_call(&mut self) {
        if self.call.is_some() {
            self.call = Some(CallPart::End);
        }
    }

    /// Whether the D-STAR call has another part.
    pub(super) const fn has_call(&self) -> bool {
        self.call.is_some()
    }

    /// Report the next part of the D-STAR call. Gives its bytes, with their
    /// address in the shared memory. The end has none.
    pub(super) fn continue_call(&mut self) -> Option<(u32, Vec<u8>)> {
        match self.call.take()? {
            CallPart::Header(header) => {
                self.call = Some(CallPart::Voice(FrameSequence::ZERO));
                self.reports.push_back(Report::Header);
                Some((HEADER, header.encode().to_vec()))
            }
            CallPart::Voice(number) => {
                let frame = VoiceFrame {
                    ambe: AMBE_SILENCE,
                    slow_data: filler(number),
                };
                self.call = Some(CallPart::Voice(number.next()));
                self.reports.push_back(Report::Voice);
                Some((VOICE, frame.to_bytes().to_vec()))
            }
            CallPart::End => {
                self.reports.push_back(Report::CallEnded);
                None
            }
        }
    }

    /// Play a part of a D-STAR call from a computer in this band. It takes the
    /// place of one that is not finished.
    pub(super) const fn play(&mut self, band: Band, part: Playback) {
        self.playback = Some((band, part));
    }

    /// Report that the part has been played. Gives the header or the text that
    /// the band has received with it, and the address for that in the shared
    /// memory.
    pub(super) fn finish_playback(&mut self) -> Option<(u32, Vec<u8>)> {
        let (band, part) = self.playback.take()?;
        let place = |address| match band {
            Band::A => address,
            Band::B => address + BAND_BYTES,
        };
        match part {
            Playback::Header(header) => {
                self.texts = TextReader::default();
                self.reports.push_back(Report::HeaderPlayed(band));
                Some((place(HEARD_HEADER), header.to_vec()))
            }
            Playback::Voice(frame) => {
                let text = self.texts.read(frame);
                if text.is_some() {
                    self.reports.push_back(Report::TextPlayed(band));
                }
                self.reports.push_back(Report::VoicePlayed(band));
                text.map(|text| (place(HEARD_TEXT), text.as_bytes().to_vec()))
            }
            Playback::End => {
                self.reports.push_back(Report::EndPlayed(band));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use dstar_gateway_core::SlowDataBlock;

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
        let packet = |command| match Order::of(command) {
            Some(Order::SendPacket(place)) => Some(place.pieces()),
            _ => None,
        };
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

    #[test]
    fn two_commands_begin_and_end_a_call() {
        let order = |kind, code, length| Order::of([kind, code, 9, length, 1, 0, 0, 0]);
        assert_eq!(order(0x82, 0x04, 1), Some(Order::BeginCall), "begin");
        assert_eq!(order(0x82, 0x22, 0), Some(Order::EndCall), "end");
        for (kind, code, length) in [(0x81, 0x04, 1), (0x82, 0x01, 1), (0x81, 0x22, 0)] {
            assert_eq!(order(kind, code, length), None, "{kind:#x} {code:#x}");
        }
    }

    #[test]
    fn a_call_is_handed_over_until_its_end() {
        let mut processor = SignalProcessor::default();
        processor.end_call();
        assert!(!processor.has_call(), "there was none to end");
        assert_eq!(processor.continue_call(), None, "and none to go on");

        let header = DstarHeader::decode(&[b'A'; 41]);
        processor.begin_call(header);
        let part = processor.continue_call();
        assert_eq!(part, Some((HEADER, header.encode().to_vec())), "the header");
        // The first of 21 frames has a mark in place of slow data.
        for slow_data in [[0x55, 0x2D, 0x16], [0x16, 0x29, 0xF5]] {
            let frame = [&AMBE_SILENCE[..], &slow_data].concat();
            assert_eq!(processor.continue_call(), Some((VOICE, frame)), "silence");
        }
        processor.end_call();
        assert!(processor.has_call(), "the end is still to come");
        assert_eq!(processor.continue_call(), None, "the end has no bytes");
        assert!(!processor.has_call(), "that was the last part");

        let reports: Vec<_> = std::iter::from_fn(|| processor.next_report()).collect();
        let expected: [&[u8]; 4] = [
            &[0x82, 0xA3, 1, 1, 0],
            &[0x82, 0xA3, 2, 1, 1],
            &[0x82, 0xA3, 3, 1, 1],
            &[0x82, 0xA2, 4, 0],
        ];
        assert_eq!(reports, expected, "the header, two frames and the end");
    }

    #[test]
    fn one_command_plays_a_part_of_a_call() {
        let order = |kind, length, part| Order::of([kind, 0x21, 9, length, part, 0, 0, 0]);
        for (part, order_a, order_b) in [
            (0, Order::PlayHeader(Band::A), Order::PlayHeader(Band::B)),
            (1, Order::PlayVoice(Band::A), Order::PlayVoice(Band::B)),
            (2, Order::PlayEnd(Band::A), Order::PlayEnd(Band::B)),
        ] {
            assert_eq!(order(0x84, 1, part), Some(order_a), "in band A");
            assert_eq!(order(0x85, 1, part), Some(order_b), "in band B");
        }
        for (kind, length, part) in [(0x84, 1, 3), (0x84, 0, 1), (0x82, 1, 1), (0x86, 1, 1)] {
            assert_eq!(order(kind, length, part), None, "{kind:#x} {length} {part}");
        }
    }

    const TEXT: [u8; 20] = *b"HELLO FROM W1AW     ";

    /// Eight voice frames with [`TEXT`].
    fn frames_with_text() -> Vec<Playback> {
        let text = SlowDataTextMessage::from_wire_bytes(TEXT);
        let parts = text.blocks().map(SlowDataBlock::fragments);
        let frames = parts.as_flattened().iter().map(|&slow_data| {
            Playback::Voice(VoiceFrame {
                ambe: AMBE_SILENCE,
                slow_data,
            })
        });
        frames.collect()
    }

    /// Play these parts, and give what the band has received with them.
    fn played(
        processor: &mut SignalProcessor,
        band: Band,
        parts: &[&[Playback]],
    ) -> Vec<(u32, Vec<u8>)> {
        let finished = parts.concat().into_iter().map(|part| {
            processor.play(band, part);
            processor.finish_playback()
        });
        finished.flatten().collect()
    }

    #[test]
    fn a_call_from_a_computer_is_played_to_its_end() {
        for (band, kind, header_place, text_place) in [
            (Band::A, 0x84, 0x8000_0C10, 0x8000_0C39),
            (Band::B, 0x85, 0x8000_1010, 0x8000_1039),
        ] {
            let mut processor = SignalProcessor::default();
            assert_eq!(processor.finish_playback(), None, "nothing to play");
            assert!(!processor.has_reports(), "nothing to report");

            let header = [b'A'; HEADER_BYTES];
            let begin = [
                Playback::Header(header),
                Playback::Voice(VoiceFrame::silence()),
            ];
            let parts: [&[_]; 3] = [&begin, &frames_with_text(), &[Playback::End]];
            let received = played(&mut processor, band, &parts);
            let expected = [(header_place, header.to_vec()), (text_place, TEXT.to_vec())];
            assert_eq!(received, expected, "the header and the text");

            let reports: Vec<_> = std::iter::from_fn(|| processor.next_report()).collect();
            let mut expected = vec![vec![kind, 0xA4, 1, 1, 0]];
            expected.extend((2..=9).map(|count| vec![kind, 0xAE, count, 0]));
            expected.push(vec![kind, 0xA4, 10, 1, 3]);
            expected.push(vec![kind, 0xAE, 11, 0]);
            expected.push(vec![kind, 0xA1, 12, 0]);
            assert_eq!(reports, expected, "header, frames, text, frame, end");
        }
    }

    #[test]
    fn a_text_belongs_to_one_call() {
        let header = [Playback::Header([0; HEADER_BYTES])];
        let mark = [Playback::Voice(VoiceFrame::silence())];
        let frames = frames_with_text();
        let (first, second) = frames.split_at(4);
        for (parts, texts, what) in [
            (&[&header[..], &mark, first, second][..], 1, "whole"),
            (&[&header, &frames, &mark, &frames], 1, "joined later"),
            (&[&header, &mark, first, &header, &mark, second], 0, "two"),
        ] {
            let received = played(&mut SignalProcessor::default(), Band::A, parts);
            let found = received.iter().filter(|(place, _)| *place == HEARD_TEXT);
            assert_eq!(found.count(), texts, "{what}");
        }
    }
}
