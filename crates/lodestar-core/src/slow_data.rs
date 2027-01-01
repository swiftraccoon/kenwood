// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Text and position in the slow data of a transmission.
//!
//! Each voice frame carries 3 bytes of slow data. A session collects them and
//! puts the text and the position into its events. The last ones stay until the
//! transmission ends.
//!
//! A position counts if
//!
//! - the sentence, D-PRS or NMEA, has a valid checksum;
//! - an NMEA sentence has a time and a position measured with satellites;
//! - no voice frame of the line got lost, and the line has only printable
//!   characters and at most 300 bytes.
//!
//! The log names what does not count. The rules are those of
//! [`APRSCollector.cpp`](https://github.com/g4klx/ircDDBGateway/blob/f5ab9f7c93c6f28147b84a8f9667f6cc4c027eaa/Common/APRSCollector.cpp)
//! in `ircDDBGateway`.

use aprs::AprsData;
use aprs::dprs::DprsPacket;
use dstar_gateway_core::{
    FrameSequence, GpsLine, SlowData, SlowDataCollector, SlowDataTextMessage,
};
use nmea_codec::{FixReader, Position, Sentence};

/// Where a station is, as it says in the slow data of its transmission.
///
/// A position comes from a D-PRS report or directly from a GPS receiver. In the
/// second case callsign and symbol are empty, and there is no comment.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GpsPosition {
    /// Callsign of the station.
    callsign: String,
    /// Latitude in degrees, positive in the north.
    latitude: f64,
    /// Longitude in degrees, positive in the east.
    longitude: f64,
    /// The APRS symbol: the character of its table, then its code. `/>` is a
    /// car.
    symbol: String,
    /// Comment of the report, if it has one.
    comment: Option<String>,
}

impl GpsPosition {
    /// Where the source of a D-PRS sentence says that it is. The place of an
    /// object that it reports does not count.
    fn from_dprs(packet: &DprsPacket) -> Option<Self> {
        let Ok(AprsData::Position(report)) = packet.data() else {
            return None;
        };
        let symbol = report.symbol();
        let comment = report.comment();
        Some(Self {
            callsign: packet.source().as_str().to_owned(),
            symbol: String::from_iter([symbol.table_char(), symbol.code_char()]),
            comment: (!comment.is_empty()).then(|| comment.to_owned()),
            ..report.position().into()
        })
    }

    /// Callsign of the station, empty for a position of a GPS receiver.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }
    /// Latitude in degrees from -90 to 90, positive in the north.
    #[must_use]
    pub const fn latitude(&self) -> f64 {
        self.latitude
    }
    /// Longitude in degrees from -180 to 180, positive in the east.
    #[must_use]
    pub const fn longitude(&self) -> f64 {
        self.longitude
    }
    /// The APRS symbol: the character of its table, then its code. Empty for a
    /// position of a GPS receiver.
    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    /// Comment of the report, if it has one.
    #[must_use]
    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }
}

impl From<Position> for GpsPosition {
    fn from(position: Position) -> Self {
        Self {
            callsign: String::new(),
            latitude: position.latitude.degrees(),
            longitude: position.longitude.degrees(),
            symbol: String::new(),
            comment: None,
        }
    }
}

/// The latest text and position of one stream.
#[derive(Debug, Default)]
pub(crate) struct StreamSlowData {
    collector: SlowDataCollector,
    receiver: FixReader,
    /// The latest text that is not blank.
    pub(crate) text: Option<String>,
    /// The latest valid position.
    pub(crate) position: Option<GpsPosition>,
}

impl StreamSlowData {
    /// Read the slow data of the next voice frame.
    ///
    /// Returns whether the text or the position is another one now.
    pub(crate) fn push(&mut self, sequence: FrameSequence, fragment: [u8; 3]) -> bool {
        let mut is_changed = false;
        for received in self.collector.push(sequence, fragment) {
            is_changed |= match received {
                Ok(SlowData::Text(message)) => update(&mut self.text, clean_text(message)),
                Ok(SlowData::Gps(line)) => {
                    let position = self.read_position(&line);
                    if position.is_none() {
                        tracing::debug!(%line, "GPS line without a valid position");
                    }
                    update(&mut self.position, position)
                }
                Ok(_) => false,
                Err(error) => {
                    tracing::debug!(%error, "slow data is damaged");
                    false
                }
            };
        }
        is_changed
    }

    /// The position in the first sentence of the line that has one and a valid
    /// checksum. What stands inside of a D-PRS sentence belongs to it.
    fn read_position(&mut self, line: &GpsLine) -> Option<GpsPosition> {
        for text in line.candidates() {
            if let Ok(packet) = text.parse::<DprsPacket>() {
                return GpsPosition::from_dprs(&packet);
            }
            if let Ok(sentence @ (Sentence::Gga(_) | Sentence::Rmc(_))) = Sentence::parse(text) {
                self.receiver.push(&sentence);
                if let Some(fix) = self.receiver.fix() {
                    return Some(fix.position().into());
                }
            }
        }
        None
    }
}

/// Store a value if there is one. Returns whether it differs from the present
/// one.
fn update<T: PartialEq>(present: &mut Option<T>, value: Option<T>) -> bool {
    let is_changed = value.is_some() && *present != value;
    if is_changed {
        *present = value;
    }
    is_changed
}

/// The text of a message without control characters and the spaces around it.
///
/// Bytes that are not UTF-8 become U+FFFD. A blank message is `None`.
fn clean_text(message: SlowDataTextMessage) -> Option<String> {
    let text =
        String::from_utf8_lossy(message.as_bytes()).replace(|c: char| c.is_ascii_control(), " ");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{GpsPosition, StreamSlowData};
    use aprs::dprs::{ChecksumPolicy, DprsPacket};
    use dstar_gateway_core::{FrameSequence, GpsLine, SlowDataBlock, SlowDataTextMessage};
    use nmea_codec::{Position, RawSentence};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    // 40.5 degrees north and 60.25 degrees west, at sea.
    const DPRS: &str = "$$CRCB852,W1AW    >APDPRS,DSTAR*:!4030.00N/06015.00W>Test";
    const RMC: &str = "$GPRMC,123456.00,A,4030.0000,N,06015.0000,W,0.0,0.0,010125,,*24";

    /// A stream that sends blocks in consecutive frames.
    struct Stream {
        slow_data: StreamSlowData,
        sequence: FrameSequence,
    }

    impl Stream {
        fn new() -> Self {
            Self {
                slow_data: StreamSlowData::default(),
                sequence: FrameSequence::ZERO,
            }
        }

        /// Returns how many frames changed the text or the position.
        fn send(&mut self, blocks: impl IntoIterator<Item = SlowDataBlock>) -> usize {
            let mut changes = 0;
            for fragment in blocks.into_iter().flat_map(SlowDataBlock::fragments) {
                if self.sequence == FrameSequence::ZERO {
                    let _sync = self.slow_data.push(self.sequence, [0x55, 0x2D, 0x16]);
                    self.sequence = self.sequence.next();
                }
                changes += usize::from(self.slow_data.push(self.sequence, fragment));
                self.sequence = self.sequence.next();
            }
            changes
        }

        fn send_line(&mut self, line: &str) -> TestResult<usize> {
            Ok(self.send(GpsLine::new(line)?.blocks()))
        }
    }

    /// The position after one line.
    fn position_in(line: &str) -> TestResult<Option<GpsPosition>> {
        let mut stream = Stream::new();
        let _changes = stream.send_line(line)?;
        Ok(stream.slow_data.position)
    }

    #[test]
    fn a_dprs_report_gives_all_fields() -> TestResult {
        let position = position_in(DPRS)?.ok_or("position")?;
        assert_eq!(position.callsign(), "W1AW", "the source without its spaces");
        assert_eq!(position.latitude(), 40.5, "north is positive");
        assert_eq!(position.longitude(), -60.25, "west is negative");
        assert_eq!(position.symbol(), "/>", "the symbol");
        assert_eq!(position.comment(), Some("Test"), "the comment");
        Ok(())
    }

    #[test]
    fn a_symbol_has_its_table_and_its_code() -> TestResult {
        // One of each table, and one with a letter on it.
        for symbol in ["/>", r"\>", "I&"] {
            let (table, code) = symbol.split_at(1);
            let line = dprs(&format!("!4030.00N{table}06015.00W{code}"))?;
            assert_eq!(
                position_in(&line)?.as_ref().map(GpsPosition::symbol),
                Some(symbol),
                "{line}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_nmea_sentence_gives_a_position_only() -> TestResult {
        assert_eq!(
            position_in(RMC)?,
            Some(GpsPosition::from(Position::new(40.5, -60.25)?)),
            "the position of the RMC sentence"
        );
        Ok(())
    }

    #[test]
    fn a_position_needs_a_valid_checksum_and_a_fix() -> TestResult {
        for line in [
            DPRS.replace("B852", "B853"),
            RMC.replace("*24", "*25"),
            RMC.replace("*24", ""),
            RawSentence::new("GPRMC,123456,V,4030.00,N,06015.00,W,0,0,010125,,")?.to_string(),
            RawSentence::new("GPGGA,123456,4030.00,N,06015.00,W,0,8,1,0,M,0,M,,")?.to_string(),
        ] {
            assert_eq!(position_in(&line)?, None, "{line}");
        }
        Ok(())
    }

    #[test]
    fn a_damaged_line_end_does_not_hide_the_next_sentence() -> TestResult {
        assert!(
            position_in(&format!("$GPGSA,A,3,04,05{RMC}"))?.is_some(),
            "the second sentence of the line has a valid checksum"
        );
        Ok(())
    }

    /// A D-PRS sentence of `W1AW` with this information and its checksum.
    fn dprs(information: &str) -> TestResult<String> {
        let sentence = format!("$$CRC0000,W1AW>APDPRS,DSTAR*:{information}");
        Ok(DprsPacket::parse(&sentence, ChecksumPolicy::Ignore)?.to_sentence())
    }

    #[test]
    fn what_stands_in_a_dprs_sentence_belongs_to_it() -> TestResult {
        let nmea = RawSentence::new("GPRMC,000000,A,1000,S,02000,W,,,,,")?;
        let nmea = nmea.as_str();
        assert!(position_in(nmea)?.is_some(), "alone it gives a position");
        let position = position_in(&dprs(&format!("!4030.00N/06015.00W>{nmea}"))?)?;
        assert_eq!(
            position.map(|position| (position.latitude, position.comment)),
            Some((40.5, Some(nmea.to_owned()))),
            "the place in the report, not the one in its comment"
        );
        assert_eq!(position_in(&dprs(&format!(">{nmea}"))?)?, None, "a status");
        Ok(())
    }

    #[test]
    fn the_place_of_an_object_is_not_that_of_the_station() -> TestResult {
        let report = "092345z4030.00N/06015.00W>";
        assert!(
            position_in(&dprs(&format!("@{report}"))?)?.is_some(),
            "the station itself"
        );
        let object = dprs(&format!(";LEADER   *{report}"))?;
        assert_eq!(position_in(&object)?, None, "an object");
        Ok(())
    }

    #[test]
    fn only_another_text_or_position_is_a_change() -> TestResult {
        let mut stream = Stream::new();
        let text = "  Lodestar".parse::<SlowDataTextMessage>()?.blocks();
        assert_eq!(stream.send(text), 1, "the first text");
        assert_eq!(stream.send(text), 0, "the same text");
        assert_eq!(
            stream.send("".parse::<SlowDataTextMessage>()?.blocks()),
            0,
            "a blank text"
        );
        assert_eq!(stream.send_line(RMC)?, 1, "the first position");
        assert_eq!(stream.send_line(RMC)?, 0, "the same position");
        assert_eq!(stream.send_line(DPRS)?, 1, "a position with a callsign");
        assert_eq!(
            stream.slow_data.text.as_deref(),
            Some("Lodestar"),
            "the text stays without its spaces"
        );
        Ok(())
    }

    #[test]
    fn unprintable_bytes_of_a_text_are_replaced() {
        let mut stream = Stream::new();
        let message = SlowDataTextMessage::from_wire_bytes(*b"\xB6A\0B                ");
        assert_eq!(stream.send(message.blocks()), 1, "the text");
        assert_eq!(
            stream.slow_data.text.as_deref(),
            Some("\u{FFFD}A B"),
            "a control character is a space"
        );
    }
}
