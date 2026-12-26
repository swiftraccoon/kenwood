//! Reading the slow data of a received stream.

use crate::header::{DstarHeader, ENCODED_LEN, crc_ccitt};
use crate::types::{FrameArrival, FrameOrder, FrameSequence};

use super::block::{SlowDataBlock, SlowDataBlockKind};
use super::error::SlowDataError;
use super::gps::{GpsLine, GpsLineBuffer};
use super::text::{SlowDataTextMessage, TextParts};

/// Something that a stream said in its slow data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SlowData {
    /// A text message.
    Text(SlowDataTextMessage),
    /// A line of GPS data.
    Gps(GpsLine),
    /// The header of the stream, repeated for stations that missed its start.
    /// Its checksum is right.
    Header(DstarHeader),
    /// A block that belongs to none of the above, such as fast data or a
    /// squelch code. Filler is left out.
    Other(SlowDataBlock),
}

/// Reads text messages, GPS lines and repeated headers from the voice frames of
/// one stream.
///
/// Push every frame with its number, and start each stream with a new value.
///
/// - A frame that came late or a second time is ignored.
/// - A gap drops the block, the GPS line and the header in progress. The parts
///   of a text message carry their number and stay.
/// - Frame 0 carries the synchronization pattern. A header does not continue
///   behind it; a GPS line and a text message do.
/// - A GPS line begins at a `$` and ends at a carriage return or a line feed.
///   Bytes before the `$` are ignored. After an error the next `$` begins a new
///   line. A line still open at the end of the stream is not reported.
///
/// ```
/// use dstar_gateway_core::{
///     FrameSequence, SlowData, SlowDataBlock, SlowDataCollector, SlowDataTextMessage,
/// };
///
/// let message: SlowDataTextMessage = "Hello from W1AW".parse()?;
///
/// let mut collector = SlowDataCollector::new();
/// let mut sequence = FrameSequence::ZERO;
/// let mut received = Vec::new();
/// for fragment in message.blocks().into_iter().flat_map(SlowDataBlock::fragments) {
///     sequence = sequence.next();
///     received.extend(collector.push(sequence, fragment));
/// }
/// assert_eq!(received, [Ok(SlowData::Text(message))]);
/// # Ok::<(), dstar_gateway_core::TextFieldError>(())
/// ```
#[derive(Debug, Clone)]
pub struct SlowDataCollector {
    order: FrameOrder,
    /// Slow data of the frame before, if it holds the first half of a block.
    first_half: Option<[u8; 3]>,
    text: TextParts,
    line: GpsLineBuffer,
    header: HeaderParts,
}

impl SlowDataCollector {
    /// Starts a stream.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            order: FrameOrder::new(),
            first_half: None,
            text: TextParts::new(),
            line: GpsLineBuffer::new(),
            header: HeaderParts::new(),
        }
    }

    /// Reads the slow data of the next voice frame, scrambled as they came.
    ///
    /// Returns what the frame completes, in the order of the bytes, and an error
    /// for everything that is dropped. Most frames complete nothing.
    #[must_use = "the received text and GPS lines are returned"]
    pub fn push(
        &mut self,
        sequence: FrameSequence,
        fragment: [u8; 3],
    ) -> Vec<Result<SlowData, SlowDataError>> {
        let mut received = Vec::new();
        match self.order.observe(sequence) {
            FrameArrival::InOrder => {}
            FrameArrival::AfterGap { missing } => {
                self.first_half = None;
                self.header.clear();
                if self.line.abandon() {
                    received.push(Err(SlowDataError::GpsGap { missing }));
                }
            }
            FrameArrival::Late => return received,
        }
        if sequence == FrameSequence::ZERO {
            self.first_half = None;
            self.header.clear();
        } else if sequence.get().is_multiple_of(2) {
            if let Some(first) = self.first_half.take() {
                self.read(
                    SlowDataBlock::from_fragments(first, fragment),
                    &mut received,
                );
            }
        } else {
            self.first_half = Some(fragment);
        }
        received
    }

    /// Reads a complete block.
    fn read(&mut self, block: SlowDataBlock, received: &mut Vec<Result<SlowData, SlowDataError>>) {
        tracing::trace!(?block, kind = ?block.kind(), "slow-data block");
        if block.kind() == SlowDataBlockKind::Header {
            received.extend(self.header.push(block).transpose());
            return;
        }
        self.header.clear();
        match block.kind() {
            SlowDataBlockKind::Text => match self.text.push(block) {
                Ok(message) => received.extend(message.map(|text| Ok(SlowData::Text(text)))),
                Err(block) => received.push(Ok(SlowData::Other(block))),
            },
            SlowDataBlockKind::Gps => {
                received.extend(block.counted_payload().iter().filter_map(|&byte| {
                    let line = self.line.push(byte).transpose()?;
                    Some(line.map(SlowData::Gps))
                }));
            }
            SlowDataBlockKind::Filler => {}
            _ => received.push(Ok(SlowData::Other(block))),
        }
    }
}

impl Default for SlowDataCollector {
    fn default() -> Self {
        Self::new()
    }
}

/// Collects the nine blocks of a repeated header: eight with five bytes, then
/// one with the last byte.
#[derive(Debug, Clone)]
struct HeaderParts {
    bytes: [u8; ENCODED_LEN],
    length: usize,
}

impl HeaderParts {
    const fn new() -> Self {
        Self {
            bytes: [0; ENCODED_LEN],
            length: 0,
        }
    }

    const fn clear(&mut self) {
        self.length = 0;
    }

    /// Adds a block and returns the header that it completes.
    ///
    /// Returns a block that does not fit into its place as it is, and starts
    /// anew.
    fn push(&mut self, block: SlowDataBlock) -> Result<Option<SlowData>, SlowDataError> {
        let count = usize::from(block.count());
        let due = (ENCODED_LEN - self.length).min(SlowDataBlock::PAYLOAD_LEN);
        let place = self.bytes.get_mut(self.length..self.length + count);
        let Some(place) = place.filter(|place| place.len() == due) else {
            self.clear();
            return Ok(Some(SlowData::Other(block)));
        };
        for (slot, byte) in place.iter_mut().zip(block.payload()) {
            *slot = byte;
        }
        self.length += count;
        if self.length < ENCODED_LEN {
            return Ok(None);
        }

        self.clear();
        let [content @ .., low, high] = &self.bytes;
        let on_wire = u16::from_le_bytes([*low, *high]);
        let computed = crc_ccitt(content);
        if on_wire == computed {
            Ok(Some(SlowData::Header(DstarHeader::decode(&self.bytes))))
        } else {
            Err(SlowDataError::HeaderChecksum { on_wire, computed })
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{SlowData, SlowDataCollector, SlowDataError};
    use crate::header::{DstarHeader, HeaderFlags};
    use crate::slowdata::{GpsLine, SlowDataBlock, SlowDataTextMessage};
    use crate::types::{Callsign, FrameSequence, Suffix};
    use crate::voice::DSTAR_SYNC_BYTES;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
    type Received = Result<SlowData, SlowDataError>;

    /// `$$CRC` line whose checksum was computed outside this crate.
    const DPRS: &str = "$$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test";
    const RMC: &str = "$GPRMC,123519,A,4030.000,N,06015.000,W,022.4,084.4,230394,003.1,W*7F";
    const FILLER: SlowDataBlock = SlowDataBlock::new(0x66, [0x66; 5]);

    /// The frames of a stream from frame 0 on, with the synchronization frames
    /// between the blocks.
    fn frames(blocks: &[SlowDataBlock]) -> Vec<(FrameSequence, [u8; 3])> {
        let mut sequence = FrameSequence::ZERO;
        let mut frames = Vec::new();
        for fragment in blocks.iter().copied().flat_map(SlowDataBlock::fragments) {
            if sequence == FrameSequence::ZERO {
                frames.push((sequence, DSTAR_SYNC_BYTES));
                sequence = sequence.next();
            }
            frames.push((sequence, fragment));
            sequence = sequence.next();
        }
        frames
    }

    /// Everything that one collector returns for these frames.
    fn collect(frames: &[(FrameSequence, [u8; 3])]) -> Vec<Received> {
        let mut collector = SlowDataCollector::new();
        frames
            .iter()
            .flat_map(|&(sequence, fragment)| collector.push(sequence, fragment))
            .collect()
    }

    fn collect_blocks(blocks: &[(u8, [u8; 5])]) -> Vec<Received> {
        let blocks: Vec<_> = blocks
            .iter()
            .map(|&(type_byte, payload)| SlowDataBlock::new(type_byte, payload))
            .collect();
        collect(&frames(&blocks))
    }

    fn line(text: &str) -> TestResult<Vec<SlowDataBlock>> {
        Ok(text.parse::<GpsLine>()?.blocks())
    }

    fn gps(text: &str) -> TestResult<Received> {
        Ok(Ok(SlowData::Gps(text.parse()?)))
    }

    #[test]
    fn text_and_lines_of_a_transmission_come_back() -> TestResult {
        let message: SlowDataTextMessage = "CQ from W1AW".parse()?;
        let blocks = [message.blocks().to_vec(), line(DPRS)?, line(RMC)?].concat();
        assert_eq!(
            collect(&frames(&blocks)),
            [Ok(SlowData::Text(message)), gps(DPRS)?, gps(RMC)?],
            "the lines continue behind synchronization frames"
        );
        Ok(())
    }

    /// The layout of `ircDDBGateway/Common/SlowDataEncoder.cpp:329-357`: after
    /// the last part of the sentence, 0x30 fills up to a multiple of 60 bytes.
    #[test]
    fn the_filled_sentence_of_the_reference_encoder_is_read() -> TestResult {
        let mut bytes = Vec::new();
        for part in format!("{DPRS}\r").as_bytes().chunks(5) {
            bytes.push(0x30 | u8::try_from(part.len())?);
            bytes.extend_from_slice(part);
        }
        bytes.resize(bytes.len().next_multiple_of(60), 0x30);
        let blocks: Vec<_> = bytes
            .as_chunks::<6>()
            .0
            .iter()
            .map(|&[type_byte, payload @ ..]| SlowDataBlock::new(type_byte, payload))
            .collect();
        assert_eq!(
            collect(&frames(&blocks)),
            [gps(DPRS)?],
            "the filler belongs to no line"
        );
        Ok(())
    }

    #[test]
    fn a_block_without_a_length_holds_five_bytes() -> TestResult {
        assert_eq!(
            collect_blocks(&[(0x30, *b"$GPGG"), (0x3F, *b"A,1\r\n")]),
            [gps("$GPGGA,1")?],
            "lengths 0 and 15"
        );
        Ok(())
    }

    #[test]
    fn a_line_begins_at_its_dollar_sign_and_ends_at_either_line_end() -> TestResult {
        assert_eq!(
            collect_blocks(&[
                (0x35, *b"M*47\r"),
                (0x35, *b"\n$A\r\n"),
                (0x35, *b"$B\n$C"),
                (0x31, *b"\rXXXX"),
            ]),
            [gps("$A")?, gps("$B")?, gps("$C")?],
            "the end of a line that began before the stream is left out"
        );
        Ok(())
    }

    #[test]
    fn a_gap_drops_the_line_and_the_next_one_is_read() -> TestResult {
        let mut stream = frames(&[line(DPRS)?, line(RMC)?].concat());
        drop(stream.drain(10..12));
        assert_eq!(
            collect(&stream),
            [Err(SlowDataError::GpsGap { missing: 2 }), gps(RMC)?],
            "a line with a hole is never returned"
        );
        Ok(())
    }

    #[test]
    fn a_gap_outside_a_line_is_no_error() -> TestResult {
        let mut stream = frames(&[vec![FILLER; 10], line(RMC)?].concat());
        drop(stream.drain(4..7));
        assert_eq!(collect(&stream), [gps(RMC)?], "nothing was dropped");
        Ok(())
    }

    #[test]
    fn a_gap_drops_the_half_block_before_it() -> TestResult {
        // Frame 2 is missing. The halves in frames 1 and 3 are no block.
        let [first, _] = SlowDataBlock::new(0xC1, *b"AAAAA").fragments();
        let [third, fourth] = SlowDataBlock::new(0xC2, *b"BBBBB").fragments();
        let stream = [(1, first), (3, third), (4, fourth)]
            .into_iter()
            .map(|(number, fragment)| Some((FrameSequence::new(number)?, fragment)))
            .collect::<Option<Vec<_>>>()
            .ok_or("a frame has a number from 0 to 20")?;
        assert_eq!(
            collect(&stream),
            [Ok(SlowData::Other(SlowDataBlock::new(0xC2, *b"BBBBB")))],
            "only the complete block"
        );
        Ok(())
    }

    #[test]
    fn text_parts_survive_a_gap() -> TestResult {
        let message: SlowDataTextMessage = "the same text again".parse()?;
        let mut stream = frames(&[message.blocks(), message.blocks()].concat());
        let _lost = stream.remove(3);
        assert_eq!(
            collect(&stream),
            [Ok(SlowData::Text(message))],
            "the second round fills the missing part"
        );
        Ok(())
    }

    #[test]
    fn late_and_repeated_frames_change_nothing() -> TestResult {
        let stream = frames(&line(DPRS)?);
        let mut repeated = Vec::new();
        for (index, &frame) in stream.iter().enumerate() {
            repeated.push(frame);
            repeated.push(frame);
            if let Some(&earlier) = index.checked_sub(2).and_then(|index| stream.get(index)) {
                repeated.push(earlier);
            }
        }
        assert_eq!(collect(&repeated), [gps(DPRS)?], "each frame counts once");
        Ok(())
    }

    #[test]
    fn an_unprintable_byte_drops_the_line() -> TestResult {
        assert_eq!(
            collect_blocks(&[
                (0x35, *b"$GPG\xFF"),
                (0x35, *b"A,1\r\n"),
                (0x33, *b"$A\r  ")
            ]),
            [Err(SlowDataError::GpsByte { byte: 0xFF }), gps("$A")?],
            "the rest of the line is ignored"
        );
        Ok(())
    }

    #[test]
    fn a_line_waits_for_its_end() {
        assert_eq!(
            collect_blocks(&[(0x35, *b"$GPGG"), (0x32, *b"A,XXX")]),
            [],
            "the stream may go on"
        );
    }

    #[test]
    fn a_line_without_an_end_is_dropped_at_the_limit() -> TestResult {
        // 60 blocks hold 300 bytes, one more than a line without its end.
        let mut blocks = vec![(0x35, *b"$AAAA")];
        blocks.extend([(0x35, *b"AAAAA"); 59]);
        blocks.push((0x35, *b"\r$B\r\n"));
        assert_eq!(
            collect_blocks(&blocks),
            [Err(SlowDataError::GpsTooLong), gps("$B")?],
            "the next line is read"
        );

        let longest = format!("${}", "A".repeat(GpsLine::MAX_LEN - 2));
        assert_eq!(
            collect(&frames(&line(&longest)?)),
            [gps(&longest)?],
            "299 bytes and a line end"
        );
        Ok(())
    }

    #[test]
    fn a_stream_may_be_joined_at_any_frame() -> TestResult {
        let stream = frames(&[line(RMC)?, line(RMC)?].concat());
        for start in 1..20 {
            assert_eq!(
                collect(stream.get(start..).ok_or("start")?).last(),
                Some(&gps(RMC)?),
                "joined at frame {start}"
            );
        }
        Ok(())
    }

    #[test]
    fn other_blocks_are_returned_and_filler_is_not() {
        let others = [
            SlowDataBlock::new(0x83, [0xDE, 0xAD, 0xBE, 0, 0]),
            SlowDataBlock::new(0xC1, [0x42, 0, 0, 0, 0]),
            SlowDataBlock::new(0xA2, [0x11, 0x22, 0, 0, 0]),
            // Texts have four parts, 0 through 3.
            SlowDataBlock::new(0x44, *b"XXXXX"),
        ];
        assert_eq!(
            collect(&frames(&[vec![FILLER], others.to_vec()].concat())),
            others.map(|block| Ok(SlowData::Other(block))),
            "each block as it came"
        );
    }

    fn header() -> DstarHeader {
        DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::from_wire_bytes(*b"D75 "),
        }
    }

    fn header_blocks(bytes: [u8; 41]) -> Vec<SlowDataBlock> {
        let (parts, rest) = bytes.as_chunks();
        let mut blocks: Vec<_> = parts
            .iter()
            .map(|&part| SlowDataBlock::new(0x55, part))
            .collect();
        for &last in rest {
            blocks.push(SlowDataBlock::new(0x51, [last, 0x66, 0x66, 0x66, 0x66]));
        }
        blocks
    }

    fn has_header(received: &[Received]) -> bool {
        received
            .iter()
            .any(|item| matches!(item, Ok(SlowData::Header(_))))
    }

    #[test]
    fn nine_blocks_repeat_the_header() {
        assert_eq!(
            collect(&frames(&header_blocks(header().encode()))),
            [Ok(SlowData::Header(header()))],
            "the checksum is right"
        );
    }

    #[test]
    fn a_header_with_a_wrong_checksum_is_an_error() {
        let mut bytes = header().encode();
        bytes[40] ^= 0x80;
        let received = collect(&frames(&header_blocks(bytes)));
        assert!(
            matches!(
                received.as_slice(),
                [Err(SlowDataError::HeaderChecksum { on_wire, computed })]
                    if on_wire ^ computed == 0x8000
            ),
            "one bit differs: {received:?}"
        );
    }

    #[test]
    fn a_header_needs_its_blocks_in_a_row() {
        let blocks = header_blocks(header().encode());
        let mut interrupted = blocks.clone();
        interrupted.insert(4, FILLER);
        assert!(
            !has_header(&collect(&frames(&interrupted))),
            "another block starts the header anew"
        );

        // With two blocks before it, its last one lies behind the next frame 0.
        let across = [vec![FILLER; 2], blocks].concat();
        assert!(
            !has_header(&collect(&frames(&across))),
            "a header does not continue behind frame 0"
        );

        // The other block is lost, in frames 9 and 10.
        let mut gapped = frames(&interrupted);
        drop(gapped.drain(9..11));
        assert!(
            !has_header(&collect(&gapped)),
            "a header does not continue behind a gap"
        );
    }

    #[test]
    fn a_block_out_of_place_does_not_hide_the_next_header() {
        let stray = SlowDataBlock::new(0x51, [1, 2, 3, 4, 5]);
        let mut blocks = header_blocks(header().encode());
        blocks.insert(0, stray);
        assert_eq!(
            collect(&frames(&blocks)),
            [Ok(SlowData::Other(stray)), Ok(SlowData::Header(header()))],
            "the stray block is returned as it is"
        );
    }

    proptest! {
        /// Whatever happens to frames on the way, a line or text that comes out
        /// is one that was sent.
        #[test]
        fn lost_and_repeated_frames_never_invent_a_line(
            fates in prop::collection::vec(0..10_u8, 400),
        ) {
            let to_error = |error: Box<dyn std::error::Error>| {
                TestCaseError::fail(error.to_string())
            };
            let message = "a text of 20 bytes"
                .parse::<SlowDataTextMessage>()
                .map_err(|error| to_error(error.into()))?;
            let round = [
                message.blocks().to_vec(),
                line(DPRS).map_err(to_error)?,
                line(RMC).map_err(to_error)?,
            ]
            .concat();
            let sent = [
                Ok(SlowData::Text(message)),
                gps(DPRS).map_err(to_error)?,
                gps(RMC).map_err(to_error)?,
            ];

            let mut arrived = Vec::new();
            let mut lost = 0;
            for (&frame, &fate) in frames(&round.repeat(6)).iter().zip(&fates) {
                match fate {
                    // After 18 lost frames the next one would look late.
                    0 if lost < 17 => lost += 1,
                    1 => {
                        lost = 0;
                        arrived.extend([frame, frame]);
                    }
                    _ => {
                        lost = 0;
                        arrived.push(frame);
                    }
                }
            }
            for item in collect(&arrived) {
                prop_assert!(
                    sent.contains(&item) || matches!(item, Err(SlowDataError::GpsGap { .. })),
                    "{item:?} was not sent"
                );
            }
        }
    }
}
