// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Positions in the slow data of a transmission: reads those that are received,
//! and makes the one that is sent.

use aprs::dprs::{DprsPacket, DprsSource};
use aprs::{AprsData, AprsSymbol, PositionReport};
use dstar_gateway_core::GpsLine;
use nmea_codec::{FixReader, NmeaError, Position, RawSentence, Sentence};

/// Reads the positions in the GPS lines of a transmission.
#[derive(Debug, Default)]
pub(crate) struct PositionReader {
    receiver: FixReader,
}

impl PositionReader {
    /// Where the station says that it is, in the first sentence of the line that
    /// tells it. `None` if no sentence does.
    ///
    /// A D-PRS sentence needs a valid checksum; an NMEA sentence, GGA or RMC,
    /// may leave it out. An NMEA sentence also needs a time, and a position
    /// that was measured with satellites. The position of an object is not that
    /// of the station.
    pub(crate) fn read(&mut self, line: &GpsLine) -> Option<Position> {
        for text in line.candidates() {
            if let Ok(packet) = text.parse::<DprsPacket>() {
                return match packet.data() {
                    Ok(AprsData::Position(report)) => Some(report.position()),
                    _ => None,
                };
            }
            if let Ok(sentence @ (Sentence::Gga(_) | Sentence::Rmc(_))) = nmea_sentence(text) {
                self.receiver.push(&sentence);
                if let Some(fix) = self.receiver.fix() {
                    return Some(fix.position());
                }
            }
        }
        None
    }
}

/// Read an NMEA sentence with or without its checksum.
fn nmea_sentence(text: &str) -> Result<Sentence, NmeaError> {
    match text.strip_prefix('$') {
        Some(body) if !body.contains('*') => RawSentence::new(body)?.try_into(),
        _ => Sentence::parse(text),
    }
}

/// The report that the operator sends: a place, a symbol of the primary APRS
/// table and a comment. `None` if one of them is not allowed.
pub(crate) fn position_report(
    latitude: f64,
    longitude: f64,
    symbol: char,
    comment: &str,
) -> Option<PositionReport> {
    Some(PositionReport {
        position: Position::new(latitude, longitude).ok()?,
        symbol: AprsSymbol::from_chars('/', symbol).ok()?,
        comment: comment.parse().ok()?,
    })
}

/// The line of GPS data with which `source` sends a report.
pub(crate) fn dprs_line(source: DprsSource, report: &PositionReport) -> GpsLine {
    let sentence = DprsPacket::position_report(source, report).to_sentence();
    GpsLine::new(&sentence)
        .unwrap_or_else(|error| unreachable!("a D-PRS sentence is a line of GPS data: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn read(line: &str) -> TestResult<Option<Position>> {
        Ok(PositionReader::default().read(&GpsLine::new(line)?))
    }

    #[test]
    fn dprs_and_nmea_sentences_give_a_position() -> TestResult {
        for (line, expected) in [
            (
                "$$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test",
                "40.500000, -60.250000",
            ),
            (
                "$GPRMC,123519,A,4030.000,N,06015.000,W,022.4,084.4,230394,003.1,W*7F",
                "40.500000, -60.250000",
            ),
            (
                "$GPGGA,123519,4030.000,N,06015.000,W,1,08,0.9,545.4,M,46.9,M,,*52",
                "40.500000, -60.250000",
            ),
        ] {
            let position = read(line)?.ok_or("position")?;
            assert_eq!(position.to_string(), expected, "{line}");
        }
        Ok(())
    }

    #[test]
    fn an_nmea_sentence_may_leave_its_checksum_out() -> TestResult {
        let position = read("$GPRMC,123519,A,4030.000,N,06015.000,W,022.4,084.4,230394,003.1,W")?
            .ok_or("position")?;
        assert_eq!(
            position.to_string(),
            "40.500000, -60.250000",
            "the position"
        );
        Ok(())
    }

    #[test]
    fn a_wrong_checksum_or_a_missing_fix_gives_no_position() -> TestResult {
        for line in [
            "$$CRCDE33,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test",
            "$GPRMC,123519,A,4030.000,N,06015.000,W,022.4,084.4,230394,003.1,W*00",
            "$GPRMC,123519,V,4030.000,N,06015.000,W,022.4,084.4,230394,003.1,W",
            "$GPGGA,123519,4030.000,N,06015.000,W,0,08,0.9,545.4,M,46.9,M,,",
            "$GPGSA,A,3,04,05,,09,12,,,24,,,,,2.5,1.3,2.1*39",
            "$hello world",
        ] {
            assert_eq!(read(line)?, None, "{line}");
        }
        Ok(())
    }

    #[test]
    fn a_dprs_sentence_with_another_report_gives_no_position() -> TestResult {
        for line in [
            // The place of an object is not that of the station.
            "$$CRC8DBC,W1AW>APDPRS,DSTAR*:;LEADER   *092345z4030.00N/06015.00W>",
            // What stands in the text of a status belongs to it.
            "$$CRCD28C,W1AW>APDPRS,DSTAR*:>at $$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test",
        ] {
            assert_eq!(read(line)?, None, "{line}");
        }
        Ok(())
    }

    #[test]
    fn a_sentence_of_another_kind_does_not_repeat_the_position() -> TestResult {
        let mut reader = PositionReader::default();
        let mut read = |line: &str| -> TestResult<_> { Ok(reader.read(&GpsLine::new(line)?)) };
        let gga = "$GPGGA,123519,4030.000,N,06015.000,W,1,08,0.9,545.4,M,46.9,M,,*52";
        let first = read(gga)?;
        assert!(first.is_some(), "the first position");
        assert_eq!(
            read("$GPGSA,A,3,04,05,,09,12,,,24,,,,,2.5,1.3,2.1*39")?,
            None,
            "the satellites in use are no position"
        );
        assert_eq!(read(gga)?, first, "a position again");
        Ok(())
    }

    #[test]
    fn a_damaged_line_end_does_not_hide_the_next_sentence() -> TestResult {
        let line = "$GPGSA,A,3,04,05                    $GPGGA,123519,4030.000,N,06015.000,W,1,08,0.9,545.4,M,46.9,M,,*52";
        assert!(
            read(line)?.is_some(),
            "the second sentence of the line has a valid checksum"
        );
        Ok(())
    }

    #[test]
    fn a_sent_position_can_be_read() -> TestResult {
        let sent = position_report(40.5, -60.25, '>', "test").ok_or("a report")?;
        let line = dprs_line(DprsSource::new("W1AW")?, &sent);
        assert_eq!(
            PositionReader::default().read(&line),
            Some(sent.position),
            "{line}"
        );
        Ok(())
    }

    #[test]
    fn a_wrong_entry_makes_no_report() {
        assert!(
            position_report(40.5, -60.25, '/', &"x".repeat(43)).is_some(),
            "the longest comment"
        );
        for (latitude, symbol, comment) in [
            (999.0, '/', String::new()),
            (0.0, ' ', String::new()),
            (0.0, '/', "bad\ncomment".to_owned()),
            (0.0, '/', "x".repeat(44)),
        ] {
            let report = position_report(latitude, 0.0, symbol, &comment);
            assert_eq!(report, None, "{latitude}, {symbol:?}, {comment:?}");
        }
    }
}
