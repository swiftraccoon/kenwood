//! A D-PRS sentence: an APRS packet as a line of text with a checksum.

use std::str::FromStr;

use ax25_codec::frame_check_sequence;

use super::{DprsError, DprsSource};
use crate::{AprsData, AprsError, PositionReport};

/// The most bytes that a D-PRS sentence can have, with the carriage return at
/// its end.
///
/// The buffer of `ircDDBGateway/Common/APRSCollector.cpp` holds as many.
pub const MAX_SENTENCE_BYTES: usize = 300;

/// The characters at the beginning of each sentence.
const PREFIX: &str = "$$CRC";

/// The route of the sentences that this crate makes.
const ROUTE: &str = "APDPRS,DSTAR*";

/// Whether the checksum of a received sentence has to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChecksumPolicy {
    /// A sentence with a wrong checksum is an error.
    Verify,
    /// A sentence with a wrong checksum is read all the same, for example to
    /// see what is wrong with it. The other rules still hold.
    Ignore,
}

/// One D-PRS sentence, taken apart.
///
/// See the [module](super) for how to write and read a position. Every other
/// APRS data can be read too:
///
/// ```
/// use aprs::AprsData;
/// use aprs::dprs::{ChecksumPolicy, DprsPacket};
///
/// let sentence = "$$CRC0000,W1AW-D>APDPRS,DSTAR*:>On the air";
/// let packet = DprsPacket::parse(sentence, ChecksumPolicy::Ignore)?;
/// assert_eq!(packet.source().as_str(), "W1AW-D");
/// let AprsData::Status(status) = packet.data()? else {
///     return Err("a status report was expected".into());
/// };
/// assert_eq!(status.text(), "On the air");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DprsPacket {
    source: DprsSource,
    route: String,
    information: String,
}

impl DprsPacket {
    /// Make the packet with which `source` reports its position.
    ///
    /// The position goes out in degrees and minutes, rounded to a hundredth of
    /// a minute, without a time.
    #[must_use]
    pub fn position_report(source: DprsSource, report: &PositionReport) -> Self {
        Self {
            source,
            route: ROUTE.to_owned(),
            information: format!("!{}", report.body()),
        }
    }

    /// Read one sentence.
    ///
    /// The text can end with a carriage return, with a carriage return and a
    /// line feed, or without both: the checksum always counts one carriage
    /// return. Blanks between the source and the `>` do not belong to the
    /// source.
    ///
    /// `sentence.parse::<DprsPacket>()` does the same with
    /// [`ChecksumPolicy::Verify`].
    ///
    /// # Errors
    ///
    /// Returns [`DprsError`] for a text that is no D-PRS sentence, is longer
    /// than [`MAX_SENTENCE_BYTES`], or carries a wrong checksum that `checksum`
    /// does not permit. The information field is not looked at.
    pub fn parse(sentence: &str, checksum: ChecksumPolicy) -> Result<Self, DprsError> {
        let numbered = sentence
            .strip_prefix(PREFIX)
            .ok_or(DprsError::MissingPrefix)?;
        let numbered = numbered.strip_suffix('\n').unwrap_or(numbered);
        let numbered = numbered.strip_suffix('\r').unwrap_or(numbered);
        let got = PREFIX.len() + numbered.len() + 1;
        if got > MAX_SENTENCE_BYTES {
            return Err(DprsError::TooLong {
                got,
                maximum: MAX_SENTENCE_BYTES,
            });
        }
        let (digits, body) = numbered.split_once(',').ok_or(DprsError::MalformedCrc)?;
        if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DprsError::MalformedCrc);
        }
        let on_wire = u16::from_str_radix(digits, 16).map_err(|_| DprsError::MalformedCrc)?;
        let computed = crc(body);
        if checksum == ChecksumPolicy::Verify && computed != on_wire {
            return Err(DprsError::CrcMismatch { computed, on_wire });
        }
        let (header, information) = body.split_once(':').ok_or(DprsError::MalformedHeader)?;
        let (source, route) = header.split_once('>').ok_or(DprsError::MalformedHeader)?;
        if !route.split(',').all(is_route_entry) {
            return Err(DprsError::MalformedHeader);
        }
        Ok(Self {
            source: DprsSource::new(source.trim_end_matches(' '))?,
            route: route.to_owned(),
            information: information.to_owned(),
        })
    }

    /// The station that sent the packet.
    #[must_use]
    pub const fn source(&self) -> &DprsSource {
        &self.source
    }

    /// The text between `>` and `:`, for example `APDPRS,DSTAR*`: the
    /// destination of the packet and its path.
    #[must_use]
    pub fn route(&self) -> &str {
        &self.route
    }

    /// The APRS information field, not decoded.
    #[must_use]
    pub fn information(&self) -> &str {
        &self.information
    }

    /// Decode the information field.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`AprsData::from_bytes_with_destination`].
    pub fn data(&self) -> Result<AprsData, AprsError> {
        let destination = self.route.split(',').next().unwrap_or_default();
        AprsData::from_bytes_with_destination(self.information.as_bytes(), destination)
    }

    /// Write the sentence, with the carriage return that ends it.
    #[must_use]
    pub fn to_sentence(&self) -> String {
        let body = format!("{}>{}:{}", self.source, self.route, self.information);
        format!("{PREFIX}{:04X},{body}\r", crc(&body))
    }
}

impl FromStr for DprsPacket {
    type Err = DprsError;

    fn from_str(sentence: &str) -> Result<Self, Self::Err> {
        Self::parse(sentence, ChecksumPolicy::Verify)
    }
}

/// The checksum of the text behind the comma, without its carriage return.
fn crc(body: &str) -> u16 {
    frame_check_sequence(&[body.as_bytes(), b"\r"].concat())
}

/// Whether `entry` can stand between two commas of a route.
fn is_route_entry(entry: &str) -> bool {
    !entry.is_empty()
        && entry
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'*'))
}

#[cfg(test)]
mod tests {
    use nmea_codec::Position;
    use proptest::prelude::{ProptestConfig, TestCaseError, prop_assert, prop_assert_eq, proptest};

    use super::*;
    use crate::{AprsPosition, AprsSymbol};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    const POSITION: &str = "!4030.00N/06015.00W>";

    #[test]
    fn the_checksum_counts_the_carriage_return() -> TestResult {
        let sentence = "$$CRC7FE5,W1AW    >APDPRS,DSTAR*:!4321.12N/07123.45W>Test";
        for line_end in ["", "\r", "\r\n"] {
            let packet: DprsPacket = format!("{sentence}{line_end}").parse()?;
            assert_eq!(packet.source().as_str(), "W1AW", "with {line_end:?}");
            assert_eq!(packet.route(), "APDPRS,DSTAR*", "with {line_end:?}");
            assert_eq!(
                packet.information(),
                "!4321.12N/07123.45W>Test",
                "with {line_end:?}"
            );
        }
        // The same text without its carriage return has another checksum.
        assert_eq!(
            frame_check_sequence(b"W1AW    >APDPRS,DSTAR*:!4321.12N/07123.45W>Test"),
            0xCD36,
            "the checksum of the text alone"
        );
        Ok(())
    }

    #[test]
    fn a_wrong_checksum_is_an_error_unless_it_is_ignored() -> TestResult {
        let sentence = format!("$$CRC0000,W1AW>APDPRS,DSTAR*:{POSITION}");
        assert_eq!(
            sentence.parse::<DprsPacket>(),
            Err(DprsError::CrcMismatch {
                computed: 0x4E26,
                on_wire: 0,
            }),
            "a reader that verifies says both checksums"
        );
        let packet = DprsPacket::parse(&sentence, ChecksumPolicy::Ignore)?;
        assert_eq!(packet.information(), POSITION, "the text is read");
        Ok(())
    }

    #[test]
    fn a_damaged_sentence_is_an_error_even_without_its_checksum() {
        for (sentence, expected) in [
            ("HELLO", DprsError::MissingPrefix),
            ("", DprsError::MissingPrefix),
            ("$$CRC12", DprsError::MalformedCrc),
            ("$$CRC123,W1AW>APDPRS:!", DprsError::MalformedCrc),
            ("$$CRCG000,W1AW>APDPRS:!", DprsError::MalformedCrc),
            ("$$CRC+123,W1AW>APDPRS:!", DprsError::MalformedCrc),
            ("$$CRC0000;W1AW>APDPRS:!", DprsError::MalformedCrc),
            ("$$CRC0000,W1AW>APDPRS", DprsError::MalformedHeader),
            ("$$CRC0000,W1AW:!", DprsError::MalformedHeader),
            ("$$CRC0000,W1AW>:!", DprsError::MalformedHeader),
            ("$$CRC0000,W1AW>APDPRS,:!", DprsError::MalformedHeader),
            ("$$CRC0000,W1AW>AP DPRS:!", DprsError::MalformedHeader),
            (
                "$$CRC0000,W1AW-16>APDPRS:!",
                DprsError::InvalidSource(crate::dprs::DprsSourceError::Suffix),
            ),
        ] {
            assert_eq!(
                DprsPacket::parse(sentence, ChecksumPolicy::Ignore),
                Err(expected),
                "the reason against {sentence:?}"
            );
        }
    }

    #[test]
    fn a_sentence_has_at_most_300_bytes() -> TestResult {
        let header = "$$CRC0000,W1AW>APDPRS,DSTAR*:>";
        let longest = format!("{header}{}", "a".repeat(299 - header.len()));
        for line_end in ["", "\r", "\r\n"] {
            let _packet =
                DprsPacket::parse(&format!("{longest}{line_end}"), ChecksumPolicy::Ignore)?;
        }
        assert_eq!(
            DprsPacket::parse(&format!("{longest}a"), ChecksumPolicy::Ignore),
            Err(DprsError::TooLong {
                got: 301,
                maximum: 300,
            }),
            "one more byte does not fit"
        );
        Ok(())
    }

    /// The position in a sentence whose checksum is not looked at.
    fn position_in(route: &str, information: &str) -> TestResult<AprsPosition> {
        let sentence = format!("$$CRC0000,W1AW-D>{route}:{information}");
        match DprsPacket::parse(&sentence, ChecksumPolicy::Ignore)?.data()? {
            AprsData::Position(position) => Ok(position),
            other => Err(format!("no position: {other:?}").into()),
        }
    }

    #[test]
    fn a_received_position_is_not_refused_for_its_comment() -> TestResult {
        for comment in [String::new(), "x|y~z".to_owned(), "a".repeat(200)] {
            let position = position_in("APDPRS,DSTAR*", &format!("{POSITION}{comment}"))?;
            assert_eq!(position.comment(), comment, "the comment");
            assert_eq!(
                position.position().to_string(),
                "40.500000, -60.250000",
                "the position before {comment:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_mic_e_report_has_its_latitude_in_the_route() -> TestResult {
        let position = position_in("S32U6T,DSTAR*", "`(_fn\"Oj/")?;
        assert_eq!(
            position.position().to_string(),
            "33.427333, -12.129000",
            "the latitude of the route and the longitude of the information"
        );
        Ok(())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn a_written_report_is_read_again(
            source in "[A-Z0-9]{1,8}|[A-Z0-9]{1,6}-([A-Z]|1[0-5]|[0-9])",
            latitude in -90.0..=90.0_f64,
            longitude in -180.0..=180.0_f64,
            table in "[/\\\\0-9A-Z]",
            // Without `_`, which makes the comment a weather report.
            code in "[!-^`-~]",
            comment in "[ -{}]{0,43}",
        ) {
            let fail = |error: &dyn std::fmt::Debug| TestCaseError::fail(format!("{error:?}"));
            let report = PositionReport {
                position: Position::new(latitude, longitude).map_err(|error| fail(&error))?,
                symbol: AprsSymbol::from_chars(
                    table.chars().next().unwrap_or('/'),
                    code.chars().next().unwrap_or('>'),
                )
                .map_err(|error| fail(&error))?,
                comment: comment.parse().map_err(|error| fail(&error))?,
            };
            let source = DprsSource::new(&source).map_err(|error| fail(&error))?;
            let packet = DprsPacket::position_report(source, &report);
            let sentence = packet.to_sentence();
            let read: DprsPacket = sentence.parse().map_err(|error| fail(&error))?;
            prop_assert_eq!(&read, &packet, "the packet in {:?}", sentence);
            let Ok(AprsData::Position(position)) = read.data() else {
                return Err(fail(&read));
            };
            prop_assert_eq!(position.symbol(), report.symbol, "the symbol in {:?}", sentence);
            // Half a hundredth of a minute, and the last digits of the sum. The
            // digits of `!DAO!` in a comment move the position by less than one
            // hundredth.
            let rounding = 1.5 / 6_000.0 + 1e-9;
            let place = position.position();
            prop_assert!(
                (place.latitude.degrees() - latitude).abs() <= rounding
                    && (place.longitude.degrees() - longitude).abs() <= rounding,
                "the position in {:?}",
                sentence
            );
        }

        #[test]
        fn every_sentence_that_was_read_can_be_written(
            header in "(W1AW(-[0-9A-Z])?>[A-Z0-9]{0,7}(,DSTAR\\*)?:)?",
            information in "[!=/@`'$:>;)_T]?\\PC{0,80}[\r\n]{0,3}",
        ) {
            let sentence = format!("$$CRC0000,{header}{information}");
            if let Ok(packet) = DprsPacket::parse(&sentence, ChecksumPolicy::Ignore) {
                let _data = packet.data();
                prop_assert_eq!(
                    packet.to_sentence().parse(),
                    Ok(packet),
                    "the packet in {:?}",
                    sentence
                );
            }
        }
    }
}
