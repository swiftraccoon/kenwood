//! A stand-in for the signal processor. It takes every command and does nothing
//! with it, except for packets and D-STAR calls. It hands over the packets that
//! the radio receives, and sends those that the main unit gives it. During a
//! D-STAR call of the radio it hands over the header and the voice, which is
//! silence. A D-STAR call from a computer it plays without a sound: it hands
//! over the header, and the texts and the lines of GPS data that it finds, and
//! asks for one frame after the other. Its own program does not run.
//!
//! In a call with data in place of voice, it sends one part of the data after
//! the other, and asks for the next one when a part is out. Such a call that a
//! band receives it hands over in parts, too.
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
/// Shared memory byte with the mode in which the unit transmits: 0 for FM, 1
/// for narrow FM, 2 for D-STAR, and 3 for a D-STAR call to the modem, which
/// does not go on the air.
pub(super) const TRANSMIT_MODE: u32 = 0x8000_0624;
/// Shared memory byte that is 1 when the call that the unit wants to begin has
/// data in place of voice.
pub(super) const HAS_DATA_TO_SEND: u32 = 0x8000_063D;
/// Shared memory with the header of the call that the unit wants to begin. It
/// has no checksum yet.
pub(super) const CALL_TO_SEND: u32 = 0x8000_0644;
/// Shared memory with the next [`DataBlock`] of that call.
pub(super) const DATA_TO_SEND: u32 = 0x8000_0681;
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
/// Shared memory for a [`DataBlock`] that band A has received: GPS data, or
/// those of a call with data in place of voice.
const HEARD_DATA: u32 = 0x8000_0C4D;
/// The most data that are handed over at once.
const DATA_BYTES: usize = 208;
/// Data in the shared memory: [`DATA_BYTES`], and a byte that says how many of
/// them are in use.
pub(super) type DataBlock = [u8; DATA_BYTES + 1];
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
/// Data that a frame has in place of its voice.
const FRAME_DATA_BYTES: usize = AMBE_SILENCE.len();
/// The header of a D-STAR call that a band receives: 660 bits at 4,800 bits per
/// second.
const HEADER_COUNTS: u64 = 660 * COUNTS_PER_SECOND / 4_800;
/// Bits per second of a packet on the air.
const BIT_RATE: u64 = 1_200;
/// Bytes that a packet has on the air besides its own: two flags and the
/// checksum.
const EXTRA_BYTES: u64 = 4;

/// Time that the header takes in a D-STAR call that the unit begins in this
/// mode, which it has at [`TRANSMIT_MODE`]. In the other modes there is no such
/// call.
pub(super) const fn sent_header_counts(mode: u8) -> Option<u64> {
    match mode {
        // In front of it go 64 and 15 bits for the synchronization.
        2 => Some((64 + 15) * COUNTS_PER_SECOND / 4_800 + HEADER_COUNTS),
        // The modem gets it without the bits on the air.
        3 => Some(FRAME_COUNTS),
        _ => None,
    }
}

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
    /// Begin to transmit in the mode at [`TRANSMIT_MODE`]. In D-STAR that is a call
    /// with the header at [`CALL_TO_SEND`], and with the first data at
    /// [`DATA_TO_SEND`] if [`HAS_DATA_TO_SEND`] says so.
    Transmit,
    /// Send the next data of that call, which are at [`DATA_TO_SEND`].
    SendData,
    /// End that call when all of it is out.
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
            (2, 0x04, 1, [1, ..]) => Some(Self::Transmit),
            (2, 0x11, 4, [s0, s1, l0, l1]) => Some(Self::SendPacket(Place {
                start: u16::from_le_bytes([s0, s1]) % RING_BYTES,
                length: u16::from_le_bytes([l0, l1]).min(RING_BYTES),
            })),
            (2, 0x20, 0, _) => Some(Self::SendData),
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
    /// The data of the D-STAR call are out, and the next ones can come.
    DataSent,
    /// The D-STAR call has ended.
    CallEnded,
    /// A band begins to receive a D-STAR call over the air.
    CallHeard(Band),
    /// The header of a call that a band receives is there. The call comes over the
    /// air, or from a computer.
    HeaderHeard(Band),
    /// A text in that call is there.
    TextHeard(Band),
    /// Data in that call are there.
    DataHeard(Band),
    /// A voice frame from a computer has been played, and the next part can come.
    VoicePlayed(Band),
    /// The call that a band receives has ended.
    EndHeard(Band),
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
            Self::DataSent => (2, 0xA1, Vec::new()),
            Self::CallEnded => (2, 0xA2, Vec::new()),
            Self::CallHeard(band) => (receiver(band), 0xA0, vec![0]),
            Self::HeaderHeard(band) => (receiver(band), 0xA4, vec![0]),
            Self::DataHeard(band) => (receiver(band), 0xA4, vec![1]),
            Self::TextHeard(band) => (receiver(band), 0xA4, vec![3]),
            Self::VoicePlayed(band) => (receiver(band), 0xAE, Vec::new()),
            Self::EndHeard(band) => (receiver(band), 0xA1, Vec::new()),
        }
    }
}

/// A D-STAR call with data in place of voice that a band receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataCall {
    /// The header of the call.
    pub header: DstarHeader,
    /// All data of the call, in the order in which they are on the air.
    pub data: Vec<u8>,
}

/// A D-STAR call that the radio has sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentCall {
    /// The header of the call.
    pub header: DstarHeader,
    /// The data that were on the air in place of voice, in their order. What was
    /// still to come when the transmitter went off is missing here. A call has
    /// data while the setting `DV Data Mode` is on, and when the radio sends its
    /// position by itself.
    pub data: Option<Vec<u8>>,
}

/// A D-STAR call of the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    next: CallPart,
    /// The unit has ordered the end. It comes when the header and all data are out.
    ends: bool,
}

/// What comes next in a D-STAR call of the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallPart {
    /// The header, and what [`Self::Data`] has after it in a call with data.
    Header(DstarHeader, Option<VecDeque<Vec<u8>>>),
    Voice(FrameSequence),
    /// The data of each frame that is still to come. After the last one the next
    /// data are asked for, and the call goes on without any until they come.
    Data(VecDeque<Vec<u8>>),
}

/// What comes next in a D-STAR call with data that a band receives.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HeardPart {
    Beginning,
    Header(DstarHeader),
    /// At most [`DATA_BYTES`].
    Data(Vec<u8>),
    End,
}

impl HeardPart {
    /// Time from the part before until this one is there.
    fn counts(&self) -> u64 {
        match self {
            Self::Beginning | Self::End => FRAME_COUNTS,
            Self::Header(_) => HEADER_COUNTS,
            Self::Data(data) => frames(data).map(|_frame| FRAME_COUNTS).sum(),
        }
    }
}

/// What each frame has that these data take on the air. Even without data there
/// is one, which has nothing.
fn frames(data: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let nothing = data.is_empty().then(Vec::new);
    let parts = data.chunks(FRAME_DATA_BYTES).map(<[u8]>::to_vec);
    nothing.into_iter().chain(parts)
}

/// The data in a block.
fn data_in(block: &DataBlock) -> &[u8] {
    let [data @ .., length] = block;
    data.get(..usize::from(*length)).unwrap_or(data)
}

/// The bytes of a [`DataBlock`] with these data, of which it takes
/// [`DATA_BYTES`].
pub(super) fn block_with(mut data: Vec<u8>) -> Vec<u8> {
    let [length, ..] = data.len().min(DATA_BYTES).to_le_bytes();
    data.resize(DATA_BYTES, 0);
    data.push(length);
    data
}

/// Where a band has what lies at `address` for band A.
const fn place_of(band: Band, address: u32) -> u32 {
    match band {
        Band::A => address,
        Band::B => address + BAND_BYTES,
    }
}

/// Part of a D-STAR call from a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Playback {
    /// The header, as the computer sent it.
    Header([u8; HEADER_BYTES]),
    Voice(VoiceFrame),
    End,
}

/// What the main unit gets besides the voice of a frame.
#[derive(Debug)]
enum Heard {
    Text(SlowDataTextMessage),
    /// GPS data, at most [`DATA_BYTES`].
    Data(Vec<u8>),
}

/// Reads the slow data in the voice frames of a call.
#[derive(Debug, Default)]
struct SlowDataReader {
    /// Reads the text in one superframe. A text that goes on in the next one is
    /// lost.
    text: SlowDataCollector,
    /// There is a text in this superframe. What follows it there is lost.
    has_text: bool,
    /// Reads the GPS data of the call.
    gps: SlowDataCollector,
    /// Number of the next frame, as soon as one with the mark of number 0 has
    /// come.
    next: Option<FrameSequence>,
    /// Lines of GPS data that the main unit has not got yet, each with a
    /// carriage return at its end.
    lines: VecDeque<u8>,
}

impl SlowDataReader {
    /// Read the next frame, and give what is there now: the text that it
    /// completes, or the next part of the lines.
    fn read(&mut self, frame: VoiceFrame) -> Option<Heard> {
        let number = if frame.slow_data == DSTAR_SYNC_BYTES {
            self.text = SlowDataCollector::new();
            self.has_text = false;
            FrameSequence::ZERO
        } else {
            self.next?
        };
        self.next = Some(number.next());
        let slow_data = if self.has_text {
            filler(number)
        } else {
            frame.slow_data
        };
        for found in self.gps.push(number, slow_data).into_iter().flatten() {
            if let SlowData::Gps(line) = found {
                self.lines.extend(line.as_str().bytes());
                self.lines.push_back(b'\r');
            }
        }
        for found in self.text.push(number, slow_data).into_iter().flatten() {
            if let SlowData::Text(text) = found {
                self.has_text = true;
                return Some(Heard::Text(text));
            }
        }
        let length = self.lines.len().min(DATA_BYTES);
        let data: Vec<_> = self.lines.drain(..length).collect();
        (!data.is_empty()).then_some(Heard::Data(data))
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
    /// The D-STAR call, while there is one.
    call: Option<Call>,
    /// What was on the air of that call, if its header was.
    sending: Option<SentCall>,
    /// The calls that were sent.
    sent_calls: Vec<SentCall>,
    /// What is still to come of the calls with data that the bands receive.
    heard: VecDeque<(Band, HeardPart)>,
    /// A part of the first of these calls was missed, and with it the rest.
    has_missed: bool,
    /// The part of a call from a computer that is played now, and its band.
    playback: Option<(Band, Playback)>,
    /// The texts and the GPS data in that call.
    slow_data: SlowDataReader,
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

    /// Hold it in reset, until it starts again. Its program forgets everything, and
    /// counts the reports from 1 after the next start. The unit relies on that: it
    /// drops a report with the number of the one before. What is on the air ends.
    pub(super) fn reset(&mut self) {
        self.drop_call();
        *self = Self {
            sent: self.take_sent(),
            sent_calls: self.take_sent_calls(),
            ..Self::default()
        };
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

    /// The bytes that are free in the ring for packets to send. A packet keeps its
    /// place until it is out.
    pub(super) fn room(&self) -> u16 {
        let waiting: usize = self.outgoing.iter().map(Vec::len).sum();
        RING_BYTES.saturating_sub(u16::try_from(waiting).unwrap_or(u16::MAX))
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

    /// Begin a D-STAR call of the radio, with voice or with these data, in place of
    /// one that has not ended.
    pub(super) fn begin_call(&mut self, header: DstarHeader, data: Option<&DataBlock>) {
        self.drop_call();
        let data = data.map(|block| frames(data_in(block)).collect());
        self.call = Some(Call {
            next: CallPart::Header(header, data),
            ends: false,
        });
    }

    /// Go on without a D-STAR call, because the unit transmits something else.
    pub(super) fn drop_call(&mut self) {
        self.call = None;
        self.sent_calls.extend(self.sending.take());
    }

    /// Send more data in the D-STAR call. In a call without data this does nothing.
    pub(super) fn send_data(&mut self, block: &DataBlock) {
        let next = self.call.as_mut().map(|call| &mut call.next);
        if let Some(CallPart::Header(_, Some(left)) | CallPart::Data(left)) = next {
            left.extend(frames(data_in(block)));
        }
    }

    /// Take the calls that were sent since the last time.
    pub(super) fn take_sent_calls(&mut self) -> Vec<SentCall> {
        std::mem::take(&mut self.sent_calls)
    }

    /// End the D-STAR call when its header and the data that are there are out.
    /// Without a call this does nothing.
    pub(super) const fn end_call(&mut self) {
        if let Some(call) = &mut self.call {
            call.ends = true;
        }
    }

    /// Whether the D-STAR call has another part.
    pub(super) const fn has_call(&self) -> bool {
        self.call.is_some()
    }

    /// Report the next part of the D-STAR call. Gives its bytes, with their
    /// address in the shared memory. The data and the end have none. The part is
    /// on the air if the radio `transmits` now.
    pub(super) fn continue_call(&mut self, transmits: bool) -> Option<(u32, Vec<u8>)> {
        let Call { next, ends } = self.call.take()?;
        if !transmits {
            self.sent_calls.extend(self.sending.take());
        }
        let (next, report, bytes) = match next {
            CallPart::Header(header, data) => {
                self.sending = transmits.then(|| SentCall {
                    header,
                    data: data.as_ref().map(|_none_yet| Vec::new()),
                });
                let voice = CallPart::Voice(FrameSequence::ZERO);
                let next = data.map_or(voice, CallPart::Data);
                let bytes = (HEADER, header.encode().to_vec());
                (next, Some(Report::Header), Some(bytes))
            }
            CallPart::Voice(number) if !ends => {
                let frame = VoiceFrame {
                    ambe: AMBE_SILENCE,
                    slow_data: filler(number),
                };
                let bytes = (VOICE, frame.to_bytes().to_vec());
                let next = CallPart::Voice(number.next());
                (next, Some(Report::Voice), Some(bytes))
            }
            CallPart::Data(mut left) if !ends || !left.is_empty() => {
                let is_last = left.len() == 1;
                let frame = left.pop_front();
                if let Some(SentCall {
                    data: Some(sent), ..
                }) = &mut self.sending
                {
                    sent.extend(frame.into_iter().flatten());
                }
                let report = (is_last && !ends).then_some(Report::DataSent);
                (CallPart::Data(left), report, None)
            }
            CallPart::Voice(_) | CallPart::Data(_) => {
                self.sent_calls.extend(self.sending.take());
                self.reports.push_back(Report::CallEnded);
                return None;
            }
        };
        self.reports.extend(report);
        self.call = Some(Call { next, ends });
        bytes
    }

    /// Let a band receive a D-STAR call with data, after those that are still to
    /// come. Gives the time until its first part is there, if no other call is
    /// received now. Before the start the call is lost.
    pub(super) fn receive_call(&mut self, band: Band, call: &DataCall) -> Option<u64> {
        if !self.has_started {
            return None;
        }
        let is_first = self.heard.is_empty();
        let data = call.data.chunks(DATA_BYTES);
        let parts = [HeardPart::Beginning, HeardPart::Header(call.header)]
            .into_iter()
            .chain(data.map(|data| HeardPart::Data(data.to_vec())))
            .chain([HeardPart::End]);
        self.heard.extend(parts.map(|part| (band, part)));
        self.next_heard().filter(|_counts| is_first)
    }

    /// Time until the next part of a call that a band receives is there, if one is
    /// still to come.
    pub(super) fn next_heard(&self) -> Option<u64> {
        self.heard.front().map(|(_band, part)| part.counts())
    }

    /// The band on which there is a call for the radio now, if there is one.
    pub(super) fn called_band(&self) -> Option<Band> {
        self.heard.front().map(|(band, _part)| *band)
    }

    /// Report the next part of a call that a band receives. Gives its bytes, with
    /// their address in the shared memory. The beginning and the end have none. A
    /// band that does not listen misses this part and the rest of the call.
    pub(super) fn hear(&mut self, listens: bool) -> Option<(u32, Vec<u8>)> {
        let (band, part) = self.heard.pop_front()?;
        self.has_missed = !listens || self.has_missed && part != HeardPart::Beginning;
        if self.has_missed {
            return None;
        }
        let (report, bytes) = match part {
            HeardPart::Beginning => (Report::CallHeard(band), None),
            HeardPart::Header(header) => {
                let header = (HEARD_HEADER, header.encode().to_vec());
                (Report::HeaderHeard(band), Some(header))
            }
            HeardPart::Data(data) => {
                let data = (HEARD_DATA, block_with(data));
                (Report::DataHeard(band), Some(data))
            }
            HeardPart::End => (Report::EndHeard(band), None),
        };
        self.reports.push_back(report);
        bytes.map(|(address, bytes)| (place_of(band, address), bytes))
    }

    /// Play a part of a D-STAR call from a computer in this band. It takes the
    /// place of one that is not finished.
    pub(super) const fn play(&mut self, band: Band, part: Playback) {
        self.playback = Some((band, part));
    }

    /// Report that the part has been played. Gives the header, the text or the
    /// GPS data that the band has received with it, and the address for that in
    /// the shared memory.
    pub(super) fn finish_playback(&mut self) -> Option<(u32, Vec<u8>)> {
        let (band, part) = self.playback.take()?;
        match part {
            Playback::Header(header) => {
                self.slow_data = SlowDataReader::default();
                self.reports.push_back(Report::HeaderHeard(band));
                Some((place_of(band, HEARD_HEADER), header.to_vec()))
            }
            Playback::Voice(frame) => {
                let received = match self.slow_data.read(frame) {
                    Some(Heard::Text(text)) => {
                        self.reports.push_back(Report::TextHeard(band));
                        Some((place_of(band, HEARD_TEXT), text.as_bytes().to_vec()))
                    }
                    Some(Heard::Data(data)) => {
                        self.reports.push_back(Report::DataHeard(band));
                        Some((place_of(band, HEARD_DATA), block_with(data)))
                    }
                    None => None,
                };
                self.reports.push_back(Report::VoicePlayed(band));
                received
            }
            Playback::End => {
                self.reports.push_back(Report::EndHeard(band));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use dstar_gateway_core::{GpsLine, GpsLineError, SlowDataBlock};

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
    fn a_reset_ends_everything_but_keeps_what_was_sent() {
        let header = DstarHeader::decode(&[b'A'; HEADER_BYTES]);
        let data = vec![b'D'];
        let call = DataCall { header, data };
        let mut processor = SignalProcessor::default();
        for _start in 0..2 {
            processor.start();
            let started = [0x80, 0x80, 1, 1, 0];
            let report = processor.next_report();
            assert_eq!(report.as_deref(), Some(&started[..]), "counted anew");
            for packet in [b"sent", b"lost"] {
                let _is_first = processor.take(packet.to_vec());
            }
            let _next = processor.finish();
            processor.begin_call(header, None);
            let _header = processor.continue_call(true);
            let heard = processor.receive_call(Band::A, &call);
            assert!(heard.is_some(), "a call for the band");
            processor.reset();
            assert!(!processor.has_reports(), "it reports nothing");
            assert_eq!(processor.receive(1), None, "it does not run");
            assert_eq!(processor.room(), RING_BYTES, "no packet waits");
            assert!(!processor.has_call(), "it sends no call");
            assert_eq!(processor.called_band(), None, "it hears none");
            assert_eq!(processor.take_sent(), [b"sent"], "it was out");
            assert_eq!(processor.take_sent_calls().len(), 1, "it was on the air");
        }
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
    fn three_commands_make_a_call() {
        let order = |kind, code, length| Order::of([kind, code, 9, length, 1, 0, 0, 0]);
        assert_eq!(order(0x82, 0x04, 1), Some(Order::Transmit), "begin");
        assert_eq!(order(0x82, 0x20, 0), Some(Order::SendData), "more data");
        assert_eq!(order(0x82, 0x22, 0), Some(Order::EndCall), "end");
        for (kind, code, length) in [
            (0x81, 0x04, 1),
            (0x82, 0x01, 1),
            (0x81, 0x20, 0),
            (0x82, 0x20, 1),
            (0x81, 0x22, 0),
        ] {
            assert_eq!(order(kind, code, length), None, "{kind:#x} {code:#x}");
        }
    }

    #[test]
    fn the_header_takes_longer_on_the_air_than_to_the_modem() {
        // 739 bits at 4,800 bits per second are 154 ms.
        let on_the_air = Some(14_287_333);
        let to_the_modem = Some(FRAME_COUNTS);
        let counts = [0, 1, 2, 3, 4].map(sent_header_counts);
        assert_eq!(counts, [None, None, on_the_air, to_the_modem, None]);
    }

    #[test]
    fn a_call_is_handed_over_until_its_end() {
        let mut processor = SignalProcessor::default();
        processor.end_call();
        assert!(!processor.has_call(), "there was none to end");
        assert_eq!(processor.continue_call(true), None, "and none to go on");

        let header = DstarHeader::decode(&[b'A'; 41]);
        processor.begin_call(header, None);
        let part = processor.continue_call(true);
        assert_eq!(part, Some((HEADER, header.encode().to_vec())), "the header");
        // The first of 21 frames has a mark in place of slow data.
        for slow_data in [[0x55, 0x2D, 0x16], [0x16, 0x29, 0xF5]] {
            let frame = [&AMBE_SILENCE[..], &slow_data].concat();
            let part = processor.continue_call(true);
            assert_eq!(part, Some((VOICE, frame)), "silence");
        }
        processor.send_data(&block(b"no data call"));
        processor.end_call();
        assert!(processor.has_call(), "the end is still to come");
        assert_eq!(processor.continue_call(true), None, "the end has no bytes");
        assert!(!processor.has_call(), "that was the last part");
        let sent = SentCall { header, data: None };
        assert_eq!(processor.take_sent_calls(), [sent], "it was voice");

        let reports: Vec<_> = std::iter::from_fn(|| processor.next_report()).collect();
        let expected: [&[u8]; 4] = [
            &[0x82, 0xA3, 1, 1, 0],
            &[0x82, 0xA3, 2, 1, 1],
            &[0x82, 0xA3, 3, 1, 1],
            &[0x82, 0xA2, 4, 0],
        ];
        assert_eq!(reports, expected, "the header, two frames and the end");
    }

    /// A block with these data in front of others that are not in use.
    fn block(data: &[u8]) -> DataBlock {
        let mut block = [b'?'; DATA_BYTES + 1];
        let length = data.len().to_le_bytes();
        for (target, byte) in block.iter_mut().zip(data) {
            *target = *byte;
        }
        for (target, byte) in block.iter_mut().skip(DATA_BYTES).zip(length) {
            *target = byte;
        }
        block
    }

    #[test]
    fn the_length_of_a_block_says_which_data_are_in_use() {
        assert_eq!(data_in(&block(b"some")), b"some", "in front");
        assert_eq!(data_in(&block(b"")), b"", "none");
        assert_eq!(data_in(&[7; DATA_BYTES + 1]), [7; 7], "seven");
        assert_eq!(
            data_in(&[0xFF; 209]),
            [0xFF; 208],
            "never the length itself"
        );
        let made = block_with(b"some".to_vec());
        assert_eq!(made.len(), DATA_BYTES + 1, "always whole");
        assert_eq!(made.first_chunk(), Some(b"some\0"), "with zeros behind");
        assert_eq!(made.last(), Some(&4), "and the length");
        assert_eq!(block_with(vec![1; 300]).last(), Some(&208), "no more fit");
    }

    #[test]
    fn a_call_with_data_asks_for_the_next_ones_when_they_are_out() {
        let header = DstarHeader::decode(&[b'A'; 41]);
        let mut processor = SignalProcessor::default();
        processor.begin_call(header, Some(&block(b"nineteen characters")));
        let parts = |processor: &mut SignalProcessor, count| {
            let parts: Vec<_> = (0..count).map(|_| processor.continue_call(true)).collect();
            (parts, codes(processor))
        };
        let whole = Some((HEADER, header.encode().to_vec()));
        let begun = parts(&mut processor, 3);
        assert_eq!(begun, (vec![whole, None, None], vec![0xA3]), "two frames");
        let first = parts(&mut processor, 3);
        assert_eq!(first, (vec![None; 3], vec![0xA1]), "one question");
        processor.send_data(&block(b"nine more"));
        let second = parts(&mut processor, 2);
        assert_eq!(second, (vec![None; 2], vec![0xA1]), "one frame");
        assert_eq!(processor.take_sent_calls(), [], "it goes on");
        processor.end_call();
        let end = parts(&mut processor, 1);
        assert_eq!(end, (vec![None], vec![0xA2]), "the end");
        assert!(!processor.has_call(), "it is over");
        let sent = SentCall {
            header,
            data: Some(b"nineteen charactersnine more".to_vec()),
        };
        assert_eq!(processor.take_sent_calls(), [sent], "all of it");
        assert_eq!(processor.take_sent_calls(), [], "only once");
    }

    /// The codes of all reports that the unit has not been given.
    fn codes(processor: &mut SignalProcessor) -> Vec<u8> {
        let reports = std::iter::from_fn(|| processor.next_report());
        reports
            .filter_map(|report| report.get(1).copied())
            .collect()
    }

    #[test]
    fn the_end_waits_for_the_header_and_the_data() {
        let header = DstarHeader::decode(&[b'A'; 41]);
        for (data, frames) in [
            (None, 0),
            (Some(&b""[..]), 1),
            (Some(b"nineteen characters"), 3),
        ] {
            let mut processor = SignalProcessor::default();
            processor.begin_call(header, data.map(block).as_ref());
            processor.end_call();
            for part in 0..=frames {
                let bytes = processor.continue_call(true);
                assert_eq!(bytes.is_some(), part == 0, "part {part} of {data:?}");
                assert!(processor.has_call(), "part {part} of {data:?}");
            }
            assert_eq!(processor.take_sent_calls(), [], "{data:?}: no end yet");
            assert_eq!(processor.continue_call(true), None, "{data:?}: the end");
            assert!(!processor.has_call(), "{data:?}: it is over");
            let asked = codes(&mut processor);
            assert_eq!(asked, [0xA3, 0xA2], "{data:?}: it asks for no more");
            let data = data.map(<[u8]>::to_vec);
            let sent = processor.take_sent_calls();
            assert_eq!(sent, [SentCall { header, data }], "all of it");
        }
    }

    /// What cuts a call off.
    type Cut = fn(&mut SignalProcessor);

    #[test]
    fn a_call_that_is_cut_off_has_what_was_on_the_air() {
        let header = DstarHeader::decode(&[b'A'; 41]);
        let cuts: [(Cut, &str); 3] = [
            (
                |processor| assert!(processor.continue_call(false).is_none()),
                "the transmitter goes off",
            ),
            (
                |processor| processor.begin_call(DstarHeader::decode(&[b'B'; 41]), None),
                "another call begins",
            ),
            (SignalProcessor::drop_call, "FM"),
        ];
        // The header, and frames with nine, nine and one of the bytes.
        for (parts, on_the_air) in [
            (1, &b""[..]),
            (2, b"nineteen "),
            (3, b"nineteen character"),
            (4, b"nineteen characters"),
        ] {
            for (cut, what) in cuts {
                let mut processor = SignalProcessor::default();
                processor.begin_call(header, Some(&block(b"nineteen characters")));
                for _part in 0..parts {
                    let _bytes = processor.continue_call(true);
                }
                assert_eq!(processor.take_sent_calls(), [], "{parts} parts: it goes on");
                cut(&mut processor);
                let data = Some(on_the_air.to_vec());
                let sent = processor.take_sent_calls();
                assert_eq!(sent, [SentCall { header, data }], "{parts} parts: {what}");
            }
        }
    }

    #[test]
    fn a_call_whose_header_is_not_on_the_air_is_not_sent() {
        let header = DstarHeader::decode(&[b'A'; 41]);
        let mut processor = SignalProcessor::default();
        processor.begin_call(header, Some(&block(b"nine byte")));
        processor.end_call();
        for transmits in [false, true, true] {
            assert!(processor.has_call(), "it goes on");
            let _bytes = processor.continue_call(transmits);
        }
        assert!(!processor.has_call(), "it is over");
        assert_eq!(codes(&mut processor), [0xA3, 0xA2], "the unit is told");
        assert_eq!(processor.take_sent_calls(), [], "nobody hears it");
    }

    #[test]
    fn a_call_with_data_is_heard_in_parts() {
        // One byte more than a block takes: 24 frames, and another one.
        let call = DataCall {
            header: DstarHeader::decode(&[b'A'; 41]),
            data: vec![b'd'; DATA_BYTES + 1],
        };
        for (band, kind, places) in [
            (Band::A, 0x84, [0x8000_0C10, 0x8000_0C4D]),
            (Band::B, 0x85, [0x8000_1010, 0x8000_104D]),
        ] {
            let mut processor = SignalProcessor::default();
            assert_eq!(processor.receive_call(band, &call), None, "not started");
            assert_eq!(processor.called_band(), None, "there is no call");
            assert_eq!(processor.hear(true), None, "nothing is heard");
            processor.has_started = true;
            let frame = Some(FRAME_COUNTS);
            assert_eq!(processor.receive_call(band, &call), frame, "it begins");
            assert_eq!(processor.receive_call(band, &call), None, "after it");
            let mut heard = Vec::new();
            for _call in 0..2 {
                let mut counts = Vec::new();
                for _part in 0..5 {
                    assert_eq!(processor.called_band(), Some(band), "there is one");
                    counts.extend(processor.next_heard());
                    heard.extend(processor.hear(true));
                }
                let expected = [
                    FRAME_COUNTS,
                    HEADER_COUNTS,
                    24 * FRAME_COUNTS,
                    FRAME_COUNTS,
                    FRAME_COUNTS,
                ];
                assert_eq!(counts, expected, "beginning, header, data, end");
            }
            assert_eq!(processor.next_heard(), None, "both are over");
            assert_eq!(processor.called_band(), None, "both are over");
            let [header_place, data_place] = places;
            let expected = [
                (header_place, call.header.encode().to_vec()),
                (data_place, block_with(vec![b'd'; DATA_BYTES])),
                (data_place, block_with(vec![b'd'])),
            ];
            assert_eq!(heard, [&expected[..], &expected].concat(), "both calls");

            let reports: Vec<_> = std::iter::from_fn(|| processor.next_report()).collect();
            let once = [
                (0xA0, Some(0)),
                (0xA4, Some(0)),
                (0xA4, Some(1)),
                (0xA4, Some(1)),
                (0xA1, None),
            ];
            let expected: Vec<_> = (1..)
                .zip([once, once].concat())
                .map(|(count, (code, part))| {
                    let part: Vec<u8> = part.into_iter().collect();
                    [&[kind, code, count, u8::from(!part.is_empty())], &part[..]].concat()
                })
                .collect();
            assert_eq!(reports, expected, "each part is told");
        }
    }

    #[test]
    fn a_band_that_does_not_listen_misses_the_rest_of_a_call() {
        let call = DataCall {
            header: DstarHeader::decode(&[b'A'; 41]),
            data: vec![b'd'; DATA_BYTES + 1],
        };
        // Its parts: the beginning, the header, two with data, the end.
        for missed in 0..5 {
            let mut processor = SignalProcessor {
                has_started: true,
                ..SignalProcessor::default()
            };
            for _call in 0..2 {
                let _counts = processor.receive_call(Band::A, &call);
            }
            let mut told = Vec::new();
            for part in 0..10 {
                let bytes = processor.hear(part != missed);
                let report = processor.next_report().is_some();
                assert!(report || bytes.is_none(), "part {part}: bytes of nothing");
                told.push(report);
            }
            let expected: Vec<_> = (0..10).map(|part| part < missed || part >= 5).collect();
            assert_eq!(told, expected, "part {missed} is missed");
            assert_eq!(processor.called_band(), None, "all is over");
        }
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

    /// Voice frames with these blocks, behind the mark of every number 0.
    fn frames_with(blocks: impl Iterator<Item = SlowDataBlock>) -> Vec<Playback> {
        let parts: Vec<_> = blocks.flat_map(SlowDataBlock::fragments).collect();
        let frames = parts.chunks(20).flat_map(|parts| {
            let mark = VoiceFrame::silence();
            let others = parts
                .iter()
                .map(move |&slow_data| VoiceFrame { slow_data, ..mark });
            std::iter::once(mark).chain(others)
        });
        frames.map(Playback::Voice).collect()
    }

    #[test]
    fn gps_data_come_in_lines() -> Result<(), GpsLineError> {
        // With its line end, this line is one byte longer than one report.
        let long = GpsLine::new(&format!("$${}", "A".repeat(DATA_BYTES - 2)))?;
        let short = GpsLine::new("$GPGGA,,,,,,0,,,,,,,,*66")?;
        for (band, kind, place) in [(Band::A, 0x84, 0x8000_0C4D), (Band::B, 0x85, 0x8000_104D)] {
            let mut processor = SignalProcessor::default();
            let lines = [&long, &short].into_iter();
            let frames = frames_with(lines.flat_map(GpsLine::blocks));
            let received = played(&mut processor, band, &[&frames]);
            let expected = [
                (long.as_str().to_owned(), 208),
                ("\r".to_owned(), 1),
                (format!("{}\r", short.as_str()), 25),
            ];
            let expected = expected.map(|(text, length)| {
                let mut bytes = text.into_bytes();
                bytes.resize(DATA_BYTES, 0);
                bytes.push(length);
                (place, bytes)
            });
            assert_eq!(received, expected, "two parts, and a line");

            let reports: Vec<_> = std::iter::from_fn(|| processor.next_report()).collect();
            let told = reports.iter().filter_map(|report| match **report {
                [kind, 0xA4, _count, 1, part] => Some((kind, part)),
                _ => None,
            });
            assert_eq!(told.collect::<Vec<_>>(), [(kind, 1); 3], "three reports");
            assert_eq!(reports.len(), frames.len() + 3, "and each frame");
        }
        Ok(())
    }

    /// A radio with firmware 1.03 did this. A superframe has ten blocks.
    #[test]
    fn a_superframe_with_a_text_has_no_gps_data() -> Result<(), GpsLineError> {
        let text = SlowDataTextMessage::from_wire_bytes(TEXT);
        let line = GpsLine::new("$GPGGA,,,,,,0,,,,,,,,*66")?;
        let filler = SlowDataBlock::new(0x66, [0x66; SlowDataBlock::PAYLOAD_LEN]);
        // Blocks before the text and after it, and what the main unit gets.
        for (before, after, expected) in [
            (0, 0, &[HEARD_TEXT][..]),
            (0, 5, &[HEARD_TEXT]),
            (0, 6, &[HEARD_TEXT, HEARD_DATA]),
            (3, 2, &[HEARD_TEXT]),
            (3, 3, &[HEARD_TEXT, HEARD_DATA]),
            (6, 0, &[HEARD_TEXT, HEARD_DATA]),
            (8, 0, &[HEARD_DATA]),
            (10, 5, &[HEARD_TEXT]),
            (10, 6, &[HEARD_TEXT, HEARD_DATA]),
        ] {
            let blocks = std::iter::repeat_n(filler, before)
                .chain(text.blocks())
                .chain(std::iter::repeat_n(filler, after))
                .chain(line.blocks());
            let frames = frames_with(blocks);
            let received = played(&mut SignalProcessor::default(), Band::A, &[&frames]);
            let places: Vec<_> = received.iter().map(|(place, _)| *place).collect();
            assert_eq!(places, expected, "{before} before, {after} after");
        }
        Ok(())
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
