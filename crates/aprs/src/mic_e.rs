//! Received Mic-E reports, the short form in which most radios send their
//! position (APRS 1.0.1 chapter 10).
//!
//! The latitude is in the destination of the packet, the longitude, speed and
//! course are in its information.

use crate::coordinates::{Angle, from_base_91, position};
use crate::error::AprsError;
use crate::position::{AprsPosition, PositionMotion};
use crate::text::without_line_end;
use crate::units::{AprsSymbol, Course, MiceSpeed, Speed, SymbolTable};

/// The message of a Mic-E report, one of eight fixed texts.
///
/// The value is the three bits that stand for it in the packet. A report can
/// have a custom message instead, whose meaning is up to its users: then
/// [`AprsPosition::mice_message`] is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MiceMessage {
    /// "Off Duty".
    OffDuty = 0b111,
    /// "En Route".
    EnRoute = 0b110,
    /// "In Service".
    InService = 0b101,
    /// "Returning".
    Returning = 0b100,
    /// "Committed".
    Committed = 0b011,
    /// "Special".
    Special = 0b010,
    /// "Priority".
    Priority = 0b001,
    /// "Emergency".
    Emergency = 0b000,
}

impl MiceMessage {
    const ALL: [Self; 8] = [
        Self::OffDuty,
        Self::EnRoute,
        Self::InService,
        Self::Returning,
        Self::Committed,
        Self::Special,
        Self::Priority,
        Self::Emergency,
    ];

    /// The three message bits, that of the first character first.
    pub(crate) const fn bits(self) -> [bool; 3] {
        let bits = self as u8;
        [bits & 0b100 != 0, bits & 0b010 != 0, bits & 0b001 != 0]
    }
}

/// The telemetry that a Mic-E report can have in place of a comment. Only old
/// devices send it (APRS 1.2, chapter 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MiceTelemetry {
    /// Channels 1 and 3, sent as `` ` `` and hexadecimal digits.
    HexadecimalTwo {
        /// The value of channel 1.
        channel_1: u8,
        /// The value of channel 3.
        channel_3: u8,
    },
    /// Channels 1 to 5, sent as `'` and hexadecimal digits.
    HexadecimalFive([u8; 5]),
    /// Channels 1 to 5, sent as `0x1D` and a byte for each.
    BinaryFive([u8; 5]),
}

fn parse_mice_position(destination: &str, info: &[u8]) -> Result<AprsPosition, AprsError> {
    let (header, optional) = info
        .split_first_chunk::<9>()
        .ok_or(AprsError::InvalidFormat)?;
    let [
        data_type,
        degrees,
        minutes,
        hundredths,
        motion @ ..,
        code,
        table,
    ] = *header;
    let destination: [u8; 6] = destination
        .as_bytes()
        .try_into()
        .map_err(|_| AprsError::InvalidFormat)?;
    if !matches!(data_type, b'`' | b'\'' | 0x1C | 0x1D) {
        return Err(AprsError::InvalidFormat);
    }

    // The six characters of the destination hold the digits of the latitude,
    // and a flag each. The first three flags are the message (APRS 1.0.1 p.44).
    let mut digits = [None; 6];
    for (digit, character) in digits.iter_mut().zip(destination) {
        *digit = mice_digit(character)?;
    }
    let [Some(tens), Some(ones), minutes_and_hundredths @ ..] = digits else {
        return Err(AprsError::InvalidCoordinates);
    };
    let [message @ .., north, offset, west] = destination;
    let (north, offset, west) = (mice_flag(north)?, mice_flag(offset)?, mice_flag(west)?);
    let (latitude, ambiguity) =
        Angle::from_digits(!north, 10 * tens + ones, minutes_and_hundredths)
            .ok_or(AprsError::InvalidCoordinates)?;

    // Longitude degree/minute/hundredth byte ranges (APRS101,pp47-48).
    if !matches!(
        [degrees, minutes, hundredths],
        [38..=127, 38..=97, 28..=127]
    ) {
        return Err(AprsError::InvalidCoordinates);
    }
    let longitude = Angle {
        negative: west,
        degrees: match degrees - 28 + if offset { 100 } else { 0 } {
            degrees @ 180..=189 => degrees - 80,
            degrees @ 190..=199 => degrees - 190,
            degrees => degrees,
        },
        minutes: (minutes - 28) % 60,
        hundredths: hundredths - 28,
    };
    let position = position(latitude, longitude, ambiguity)?;

    let motion = decode_mice_speed_course(motion)?;
    let symbol = AprsSymbol::new(SymbolTable::try_from(table)?, code)?;
    let telemetry = mice_telemetry(optional);
    let comment = match telemetry {
        Some(_) => &[],
        None => without_line_end(optional),
    };

    Ok(AprsPosition::new(position, symbol)
        .with_motion(motion)
        .with_comment(comment)
        .with_mice(
            mice_decode_message(message),
            mice_decode_altitude(comment),
            telemetry,
            ambiguity,
        ))
}

impl AprsPosition {
    /// Read the information of a Mic-E report, which begins with `` ` ``, `'`,
    /// `0x1C` or `0x1D`. `destination` is the callsign that the packet was sent
    /// to; its six characters are the latitude, the message and the signs of
    /// both coordinates.
    ///
    /// ```
    /// use aprs::{AprsPosition, MiceMessage};
    ///
    /// let report = AprsPosition::from_mice_bytes("S32U6T", b"`(_fn\"Oj/")?;
    /// assert_eq!(report.mice_message(), Some(MiceMessage::Returning));
    /// assert_eq!(report.position().to_string(), "33.427333, -12.129000");
    /// # Ok::<(), aprs::AprsError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] when `destination` does not have six
    /// characters, the information is shorter than nine bytes or begins with
    /// another one, or the speed and course are malformed;
    /// [`AprsError::InvalidCoordinates`] for a latitude or longitude that cannot
    /// be read; and [`AprsError::InvalidSymbolTable`] and
    /// [`AprsError::InvalidSymbol`] for the symbol.
    pub fn from_mice_bytes(destination: &str, info: &[u8]) -> Result<Self, AprsError> {
        parse_mice_position(destination, info)
    }
}

/// Read the telemetry that can stand in place of the comment. A comment can
/// begin with `` ` `` or `'` as well: many radios name their model that way.
fn mice_telemetry(bytes: &[u8]) -> Option<MiceTelemetry> {
    // The last of these values can be the byte of a line end.
    if let Some((&[0x1D, channels @ ..], rest)) = bytes.split_first_chunk::<6>()
        && without_line_end(rest).is_empty()
    {
        return Some(MiceTelemetry::BinaryFive(channels));
    }
    match without_line_end(bytes) {
        [b'`', digits @ ..] => {
            let [channel_1, channel_3] = hexadecimal_channels(digits)?;
            Some(MiceTelemetry::HexadecimalTwo {
                channel_1,
                channel_3,
            })
        }
        [b'\'', digits @ ..] => hexadecimal_channels(digits).map(MiceTelemetry::HexadecimalFive),
        _ => None,
    }
}

/// Read channels of two hexadecimal digits each, and nothing else.
fn hexadecimal_channels<const CHANNELS: usize>(digits: &[u8]) -> Option<[u8; CHANNELS]> {
    let (pairs, rest) = digits.as_chunks::<2>();
    if pairs.len() != CHANNELS || !rest.is_empty() {
        return None;
    }
    let mut channels = [0; CHANNELS];
    for (channel, &[high, low]) in channels.iter_mut().zip(pairs) {
        *channel = (hexadecimal_digit(high)? << 4) | hexadecimal_digit(low)?;
    }
    Some(channels)
}

fn hexadecimal_digit(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// Read the speed and course in the three bytes `SP`, `DC` and `SE` (APRS 1.0.1
/// p.52). A course of zero means that the station does not know it.
///
/// ```text
/// speed  = (SP - 28) * 10 + (DC - 28) / 10        less 800 from 800 on
/// course = ((DC - 28) mod 10) * 100 + (SE - 28)   less 400 from 400 on
/// ```
fn decode_mice_speed_course(motion: [u8; 3]) -> Result<PositionMotion, AprsError> {
    if !matches!(motion, [28..=127, 28..=127, 28..=127]) {
        return Err(AprsError::InvalidFormat);
    }
    let [sp, dc, se] = motion.map(|byte| u16::from(byte - 28));
    let mut speed_raw = sp * 10 + dc / 10;
    let mut course_raw = (dc % 10) * 100 + se;
    if speed_raw >= 800 {
        speed_raw -= 800;
    }
    if course_raw >= 400 {
        course_raw -= 400;
    }
    let _representable = MiceSpeed::new(speed_raw)?;
    let course = if course_raw == 0 {
        None
    } else {
        Some(Course::new(course_raw)?)
    };
    Ok(PositionMotion::new(
        Some(Speed::from_knots(f64::from(speed_raw))?),
        course,
    ))
}

/// The latitude digit of a character in the destination, or `None` when the
/// sender left it out (APRS 1.0.1 p.44).
const fn mice_digit(character: u8) -> Result<Option<u8>, AprsError> {
    match character {
        b'0'..=b'9' => Ok(Some(character - b'0')),
        b'A'..=b'J' => Ok(Some(character - b'A')),
        b'P'..=b'Y' => Ok(Some(character - b'P')),
        b'K' | b'L' | b'Z' => Ok(None),
        _ => Err(AprsError::InvalidCoordinates),
    }
}

/// Whether the flag of a character in the destination is set (APRS 1.0.1 p.44).
/// The first three flags are the message bits, the others say north, 100
/// degrees more, and west.
///
/// The letters A to K have none. They make a message a custom one, and are not
/// allowed in the last three characters.
const fn mice_flag(character: u8) -> Result<bool, AprsError> {
    match character {
        b'0'..=b'9' | b'L' => Ok(false),
        b'P'..=b'Z' => Ok(true),
        _ => Err(AprsError::InvalidCoordinates),
    }
}

/// The message in the first three characters of the destination, or `None` for
/// a custom one.
fn mice_decode_message(characters: [u8; 3]) -> Option<MiceMessage> {
    let mut bits = 0;
    for character in characters {
        bits = (bits << 1) | u8::from(mice_flag(character).ok()?);
    }
    MiceMessage::ALL
        .into_iter()
        .find(|message| *message as u8 == bits)
}

/// The altitude in meters that a Mic-E comment has as three base-91 digits and
/// a `}`, counted from 10,000 meters below sea level (APRS 1.0.1 §10.1.1).
fn mice_decode_altitude(comment: &[u8]) -> Option<i32> {
    comment
        .windows(4)
        .filter_map(|window| window.strip_suffix(b"}"))
        .find_map(from_base_91)
        .and_then(|meters| i32::try_from(meters).ok())
        .map(|meters| meters - 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::PositionAmbiguity;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parse_mice_basic() -> TestResult {
        // The digits 351550 and the message Off Duty.
        let dest = "SUQU5P";
        let info: &[u8] = &[
            0x60, // Mic-E current data type
            125,  // longitude degrees + 28 = 97+28
            73,   // longitude minutes + 28 = 45+28
            58,   // longitude hundredths + 28 = 30+28
            40,   // speed/course byte 1
            40,   // speed/course byte 2
            40,   // speed/course byte 3
            b'>', // symbol code
            b'/', // symbol table
        ];

        let pos = parse_mice_position(dest, info)?;
        assert_eq!(pos.timestamp(), None);
        assert_eq!(
            pos.position().to_string(),
            "35.258333, -97.755000",
            "position of the report"
        );
        assert_eq!(pos.symbol().code_char(), '>');
        assert_eq!(pos.symbol().table_char(), '/');
        assert_eq!(pos.speed().map(Speed::as_knots), Some(121.0));
        assert_eq!(pos.course().map(Course::as_degrees), Some(212));
        Ok(())
    }

    #[test]
    fn parse_mice_accepts_all_binary_telemetry_octets() -> TestResult {
        let info: &[u8] = &[
            0x60, 125, 73, 58, 40, 40, 40, b'>', b'/', 0x1D, 0x80, 0x00, 0xFF, 0x7F, 0x01,
        ];

        let position = parse_mice_position("SUQU5P", info)?;
        assert_eq!(
            position.mice_telemetry(),
            Some(MiceTelemetry::BinaryFive([0x80, 0x00, 0xFF, 0x7F, 0x01]))
        );
        assert_eq!(position.comment(), "");
        assert_eq!(position.mice_altitude_m(), None);
        Ok(())
    }

    #[test]
    fn parse_mice_decodes_printable_telemetry_forms() -> TestResult {
        let mandatory = [0x60, 125, 73, 58, 40, 40, 40, b'>', b'/'];

        let mut two = mandatory.to_vec();
        two.extend_from_slice(b"`00fF");
        assert_eq!(
            parse_mice_position("SUQU5P", &two)?.mice_telemetry(),
            Some(MiceTelemetry::HexadecimalTwo {
                channel_1: 0,
                channel_3: 255,
            })
        );

        let mut five = mandatory.to_vec();
        five.extend_from_slice(b"'00017f80FF");
        assert_eq!(
            parse_mice_position("SUQU5P", &five)?.mice_telemetry(),
            Some(MiceTelemetry::HexadecimalFive([0, 1, 127, 128, 255]))
        );
        Ok(())
    }

    #[test]
    fn a_text_that_begins_like_telemetry_is_the_comment() -> TestResult {
        for (text, comment, altitude) in [
            // Radios begin and end their text with the name of their model.
            (
                b"`\"4T}On the way_0".as_slice(),
                "`\"4T}On the way_0",
                Some(61),
            ),
            (b"`_0", "`_0", None),
            (b"'Tracker|3", "'Tracker|3", None),
            // Telemetry has another number of digits.
            (b"`00f", "`00f", None),
            (b"`00fFF", "`00fFF", None),
            (b"'00017f80", "'00017f80", None),
            (b"`+F00", "`+F00", None),
            (b"'00017f80Fg", "'00017f80Fg", None),
            (
                b"\x1D\x01\x02\x03\x04",
                "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}",
                None,
            ),
        ] {
            let mut info = vec![0x60, 125, 73, 58, 40, 40, 40, b'>', b'/'];
            info.extend_from_slice(text);
            let report = parse_mice_position("SUQU5P", &info)?;
            assert_eq!(report.comment(), comment, "{report:?}");
            assert_eq!(report.mice_telemetry(), None, "{report:?}");
            assert_eq!(report.mice_altitude_m(), altitude, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn a_character_of_the_destination_has_a_digit_and_a_flag() {
        let refused = AprsError::InvalidCoordinates;
        for (character, digit, flag) in [
            (b'0', Some(0), Ok(false)),
            (b'9', Some(9), Ok(false)),
            (b'L', None, Ok(false)),
            (b'P', Some(0), Ok(true)),
            (b'Y', Some(9), Ok(true)),
            (b'Z', None, Ok(true)),
            // These say that the message is a custom one, and have no flag.
            (b'A', Some(0), Err(refused.clone())),
            (b'J', Some(9), Err(refused.clone())),
            (b'K', None, Err(refused.clone())),
        ] {
            let name = char::from(character);
            assert_eq!(mice_digit(character), Ok(digit), "{name}");
            assert_eq!(mice_flag(character), flag, "{name}");
        }
        for character in *b"MO/:@[a " {
            let name = char::from(character);
            assert_eq!(mice_digit(character), Err(refused.clone()), "{name}");
            assert_eq!(mice_flag(character), Err(refused.clone()), "{name}");
        }
    }

    #[test]
    fn the_last_flags_of_the_destination_are_north_offset_and_west() -> TestResult {
        for (destination, position) in [
            ("SUQU5P", "35.258333, -97.755000"),
            ("SUQU50", "35.258333, 97.755000"),
            ("SUQ55P", "-35.258333, -97.755000"),
            // A digit that is left out has the flag of a digit or a letter.
            ("SUQU5L", "35.258333, 97.755000"),
            ("SUQU5Z", "35.258333, -97.755000"),
            ("350LLL", "-35.000000, 97.666667"),
            // 97 degrees and 100 are 197, which stands for 7.
            ("SUQUUP", "35.258333, -7.755000"),
        ] {
            let info = [0x60, 125, 73, 58, 40, 40, 40, b'>', b'/'];
            assert_eq!(
                parse_mice_position(destination, &info)?
                    .position()
                    .to_string(),
                position,
                "{destination}"
            );
        }
        Ok(())
    }

    #[test]
    fn parse_mice_invalid_type() {
        assert!(
            parse_mice_position("SUQU5P", b"!test data").is_err(),
            "non-mic-e type"
        );
    }

    #[test]
    fn parse_mice_too_short() {
        assert!(
            parse_mice_position("SHORT", &[0x60, 1, 2]).is_err(),
            "too-short rejected",
        );
    }

    #[test]
    fn parse_mice_speed_alt_encoding_subtracts_800() -> TestResult {
        // From 800 on, 800 is subtracted (APRS 1.0.1 p.52). The first of the
        // three bytes counts ten knots, less 28.
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, 108, 28, 28, b'>', b'/'];
        let pos = parse_mice_position(dest, info)?;
        assert_eq!(pos.speed().map(Speed::as_knots), Some(0.0));
        Ok(())
    }

    #[test]
    fn parse_mice_speed_alt_encoding_decodes_20kt() -> TestResult {
        // `n` is 110: (110 - 28) * 10 - 800 = 20.
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, b'n', 28, 28, b'>', b'/'];
        let pos = parse_mice_position(dest, info)?;
        assert_eq!(pos.speed().map(Speed::as_knots), Some(20.0));
        Ok(())
    }

    #[test]
    fn parse_mice_course_alt_encoding_subtracts_400() -> TestResult {
        // From 400 on, 400 is subtracted (APRS 1.0.1 p.52). The bytes of the
        // example on p.53 are 34 and 79: (34 - 28) * 100 + 79 - 28 = 651.
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, b'n', b'"', b'O', b'j', b'/'];
        let pos = parse_mice_position(dest, info)?;
        assert_eq!(
            pos.speed().map(Speed::as_knots),
            Some(20.0),
            "spec p.53 speed"
        );
        assert_eq!(
            pos.course().map(Course::as_degrees),
            Some(251),
            "spec p.53 course"
        );
        Ok(())
    }

    #[test]
    fn three_characters_hold_the_message() {
        for (characters, message) in [
            (*b"PPP", Some(MiceMessage::OffDuty)),
            (*b"PP0", Some(MiceMessage::EnRoute)),
            (*b"P0P", Some(MiceMessage::InService)),
            (*b"P00", Some(MiceMessage::Returning)),
            (*b"0PP", Some(MiceMessage::Committed)),
            (*b"0P0", Some(MiceMessage::Special)),
            (*b"00P", Some(MiceMessage::Priority)),
            (*b"000", Some(MiceMessage::Emergency)),
            // Y and 9 hold the last digit, Z and L leave one out.
            (*b"Y9Z", Some(MiceMessage::InService)),
            (*b"LZL", Some(MiceMessage::Special)),
            // One letter from A to K makes it a custom message.
            (*b"APP", None),
            (*b"PJP", None),
            (*b"00K", None),
        ] {
            assert_eq!(
                mice_decode_message(characters),
                message,
                "{}",
                characters.escape_ascii()
            );
            if let Some(message) = message {
                assert_eq!(
                    message.bits(),
                    characters.map(|character| character >= b'P'),
                    "{message:?}"
                );
            }
        }
    }

    #[test]
    fn mice_decode_altitude_sea_level() -> TestResult {
        // The altitude counts from 10,000 meters below the sea.
        let altitude = mice_decode_altitude(b"\"3r}").ok_or("missing altitude")?;
        assert_eq!(altitude, 0);
        Ok(())
    }

    #[test]
    fn mice_decode_altitude_absent() {
        assert_eq!(mice_decode_altitude(b"no altitude here"), None);
        assert_eq!(mice_decode_altitude(b""), None);
        assert_eq!(mice_decode_altitude(b"abc"), None);
    }

    #[test]
    fn parse_mice_populates_message_and_altitude() -> TestResult {
        let mut info = vec![0x60u8, 125, 73, 58, 40, 40, 40, b'>', b'/'];
        info.extend_from_slice(b"\"3r}");
        let pos = parse_mice_position("SUQU5P", &info)?;
        assert_eq!(pos.mice_message(), Some(MiceMessage::OffDuty));
        assert_eq!(pos.mice_altitude_m(), Some(0));
        Ok(())
    }

    #[test]
    fn parse_mice_course_zero_is_none() -> TestResult {
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, 28, 28, 28, b'>', b'/'];
        let pos = parse_mice_position(dest, info)?;
        assert_eq!(pos.speed().map(Speed::as_knots), Some(0.0));
        assert_eq!(pos.course(), None);
        Ok(())
    }

    #[test]
    fn mice_rejects_low_longitude_bytes() {
        // The table of the degrees begins at 38.
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 27, 73, 58, 40, 40, 40, b'>', b'/'];
        assert_eq!(
            parse_mice_position(dest, info),
            Err(AprsError::InvalidCoordinates)
        );
    }

    #[test]
    fn mice_rejects_zero_longitude_byte() {
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 0, 58, 40, 40, 40, b'>', b'/'];
        assert_eq!(
            parse_mice_position(dest, info),
            Err(AprsError::InvalidCoordinates)
        );
    }

    #[test]
    fn mice_accepts_minimum_valid_byte() {
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 38, 38, 28, 40, 40, 40, b'>', b'/'];
        assert!(parse_mice_position(dest, info).is_ok(), "min bytes ok");
    }

    #[test]
    fn mice_speed_byte_below_28_is_rejected() {
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, 27, 40, 40, b'>', b'/'];
        assert!(parse_mice_position(dest, info).is_err());
    }

    #[test]
    fn mice_course_byte_below_28_is_rejected() {
        let dest = "SUQU5P";
        let info: &[u8] = &[0x60, 125, 73, 58, 40, 40, 27, b'>', b'/'];
        assert!(parse_mice_position(dest, info).is_err());
    }

    #[test]
    fn mice_ambiguity_masks_both_coordinates_from_the_primary_example() -> TestResult {
        let info = b"`(_fn\"Oj/";
        for (destination, ambiguity, position) in [
            (
                "T4SQPZ",
                PositionAmbiguity::OneDigit,
                "44.516667, -112.128333",
            ),
            (
                "T4SQZZ",
                PositionAmbiguity::TwoDigits,
                "44.516667, -112.116667",
            ),
            (
                "T4SZZZ",
                PositionAmbiguity::ThreeDigits,
                "44.500000, -112.000000",
            ),
            (
                "T4ZZZZ",
                PositionAmbiguity::FourDigits,
                "44.000000, -112.000000",
            ),
        ] {
            let report = AprsPosition::from_mice_bytes(destination, info)?;
            assert_eq!(report.ambiguity(), ambiguity, "{destination}");
            assert_eq!(report.position().to_string(), position, "{destination}");
        }
        Ok(())
    }

    #[test]
    fn mice_destination_and_coordinate_bytes_enforce_the_wire_table() -> TestResult {
        let valid = [b'`', 125, 73, 58, 40, 40, 40, b'>', b'/'];
        for destination in [
            "SUQU5PX", "KUQU5P", "SUQUKP", "SUQA5P", "SUQULP", "SUQUZP", "960000",
        ] {
            assert!(
                AprsPosition::from_mice_bytes(destination, &valid).is_err(),
                "accepted {destination}"
            );
        }
        for (index, byte) in [
            (1, 37),
            (1, 128),
            (2, 37),
            (2, 98),
            (3, 27),
            (3, 128),
            (4, 128),
            (5, 128),
            (6, 128),
        ] {
            let mut malformed = valid;
            *malformed.get_mut(index).ok_or("coordinate field")? = byte;
            assert!(
                AprsPosition::from_mice_bytes("SUQU5P", &malformed).is_err(),
                "accepted byte {byte} at {index}"
            );
        }
        let edge = [b'`', 107, 87, 127, 28, 28, 28, b'>', b'/'];
        assert_eq!(
            AprsPosition::from_mice_bytes("SUQUPP", &edge)?
                .position()
                .to_string(),
            "35.250000, -179.999833",
            "the last longitude of the table"
        );
        Ok(())
    }
}
