//! The text forms of a position and its symbol.
//!
//! A report gives them in degrees and minutes, `4903.50N/07201.75W-`, or
//! compressed, `/5L!!<*e7>` (APRS 1.0.1 chapters 6, 8 and 9). A Mic-E packet
//! spreads the same degrees and minutes over two fields (chapter 10).

use nmea_codec::Position;

use crate::error::AprsError;
use crate::packet::PositionAmbiguity;
use crate::units::{AprsSymbol, SymbolTable};

/// The compressed latitude counts from the north pole in steps of this part of
/// a degree.
const LATITUDE_STEPS: f64 = 380_926.0;

/// The compressed longitude counts from 180 degrees west in steps of this part
/// of a degree.
const LONGITUDE_STEPS: f64 = 190_463.0;

/// A latitude or longitude in whole degrees, whole minutes and hundredths of a
/// minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Angle {
    /// Whether it is south or west.
    pub(crate) negative: bool,
    pub(crate) degrees: u8,
    pub(crate) minutes: u8,
    pub(crate) hundredths: u8,
}

impl Angle {
    /// The latitude and the longitude of `position`, each rounded to a
    /// hundredth of a minute.
    pub(crate) fn pair(position: Position) -> [Self; 2] {
        [position.latitude.degrees(), position.longitude.degrees()].map(Self::nearest)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a coordinate has at most 180 degrees, which are 1,080,000 hundredths of a minute"
    )]
    fn nearest(degrees: f64) -> Self {
        let hundredths = (degrees.abs() * 6_000.0).round() as u32;
        Self {
            negative: degrees < 0.0,
            degrees: (hundredths / 6_000) as u8,
            minutes: (hundredths / 100 % 60) as u8,
            hundredths: (hundredths % 100) as u8,
        }
    }

    /// The angle whose minutes have the four digits of `MM.hh`, and how many of
    /// them its sender left out at the end.
    ///
    /// Returns `None` when a digit follows one that is left out.
    pub(crate) fn from_digits(
        negative: bool,
        degrees: u8,
        minutes: [Option<u8>; 4],
    ) -> Option<(Self, PositionAmbiguity)> {
        let ambiguity = match minutes {
            [Some(_), Some(_), Some(_), Some(_)] => PositionAmbiguity::None,
            [Some(_), Some(_), Some(_), None] => PositionAmbiguity::OneDigit,
            [Some(_), Some(_), None, None] => PositionAmbiguity::TwoDigits,
            [Some(_), None, None, None] => PositionAmbiguity::ThreeDigits,
            [None, None, None, None] => PositionAmbiguity::FourDigits,
            _ => return None,
        };
        let [tens, ones, tenths, hundredths] = minutes.map(Option::unwrap_or_default);
        let angle = Self {
            negative,
            degrees,
            minutes: 10 * tens + ones,
            hundredths: 10 * tenths + hundredths,
        };
        Some((angle, ambiguity))
    }

    /// Decimal degrees, without the digits that `ambiguity` leaves out.
    fn decimal(self, ambiguity: PositionAmbiguity) -> f64 {
        let minutes = 100 * u16::from(self.minutes) + u16::from(self.hundredths);
        let hundredths =
            6_000 * u32::from(self.degrees) + u32::from(ambiguity.mask_minute_hundredths(minutes));
        let degrees = f64::from(hundredths) / 6_000.0;
        if self.negative { -degrees } else { degrees }
    }
}

/// The position of a latitude and a longitude, both without the digits that
/// `ambiguity` leaves out.
///
/// # Errors
///
/// Returns [`AprsError::InvalidCoordinates`] for 60 minutes and more, and for a
/// place that is not on the earth.
pub(crate) fn position(
    latitude: Angle,
    longitude: Angle,
    ambiguity: PositionAmbiguity,
) -> Result<Position, AprsError> {
    if latitude.minutes >= 60 || longitude.minutes >= 60 {
        return Err(AprsError::InvalidCoordinates);
    }
    Position::new(latitude.decimal(ambiguity), longitude.decimal(ambiguity))
        .map_err(|_| AprsError::InvalidCoordinates)
}

/// The 19 characters of a position and symbol in degrees and minutes.
pub(crate) fn uncompressed(position: Position, symbol: AprsSymbol) -> String {
    let [latitude, longitude] = Angle::pair(position);
    format!(
        "{:02}{:02}.{:02}{}{}{:03}{:02}.{:02}{}{}",
        latitude.degrees,
        latitude.minutes,
        latitude.hundredths,
        if latitude.negative { 'S' } else { 'N' },
        symbol.table_char(),
        longitude.degrees,
        longitude.minutes,
        longitude.hundredths,
        if longitude.negative { 'W' } else { 'E' },
        symbol.code_char(),
    )
}

/// A position and symbol at the start of a report, and what follows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Located<'a> {
    pub(crate) position: Position,
    pub(crate) ambiguity: PositionAmbiguity,
    pub(crate) symbol: AprsSymbol,
    pub(crate) rest: &'a [u8],
}

/// Read a position and symbol in degrees and minutes.
///
/// # Errors
///
/// Returns [`AprsError::InvalidFormat`] when `body` has fewer than 19 bytes,
/// [`AprsError::InvalidCoordinates`] for a latitude or longitude that is
/// malformed, and the errors of [`AprsSymbol::new`].
pub(crate) fn read_uncompressed(body: &[u8]) -> Result<Located<'_>, AprsError> {
    let (latitude, rest) = take::<8>(body)?;
    let ([table], rest) = take(rest)?;
    let (longitude, rest) = take::<9>(rest)?;
    let ([code], rest) = take(rest)?;
    let (latitude, ambiguity) =
        read_angle(latitude, *b"NS").ok_or(AprsError::InvalidCoordinates)?;
    let (longitude, spaces) = read_angle(longitude, *b"EW").ok_or(AprsError::InvalidCoordinates)?;
    // The latitude says how many digits are left out of both (chapter 6).
    if spaces != PositionAmbiguity::None && spaces != ambiguity {
        return Err(AprsError::InvalidCoordinates);
    }
    Ok(Located {
        position: position(latitude, longitude, ambiguity)?,
        ambiguity,
        symbol: AprsSymbol::new(SymbolTable::try_from(*table)?, *code)?,
        rest,
    })
}

/// Read `DDMM.hh` or `DDDMM.hh` and the letter behind it, which is one of
/// `sides`: north and south, or east and west. A space stands for a digit that
/// the sender leaves out.
fn read_angle(field: &[u8], sides: [u8; 2]) -> Option<(Angle, PositionAmbiguity)> {
    let [degrees @ .., tens, ones, b'.', tenths, hundredths, side] = field else {
        return None;
    };
    let negative = sides.iter().position(|known| known == side)? == 1;
    let degrees = degrees.iter().try_fold(0_u8, |degrees, byte| {
        degrees.checked_mul(10)?.checked_add(digit(*byte)?)
    })?;
    let mut minutes = [None; 4];
    for (minute, byte) in minutes.iter_mut().zip([tens, ones, tenths, hundredths]) {
        if *byte != b' ' {
            *minute = Some(digit(*byte)?);
        }
    }
    Angle::from_digits(negative, degrees, minutes)
}

const fn digit(byte: u8) -> Option<u8> {
    if byte.is_ascii_digit() {
        Some(byte - b'0')
    } else {
        None
    }
}

/// The first 10 bytes of a compressed position and symbol. Three more follow,
/// for the course and speed, a radio range or the altitude.
pub(crate) fn compressed(position: Position, symbol: AprsSymbol) -> [u8; 10] {
    let latitude = LATITUDE_STEPS * (90.0 - position.latitude.degrees());
    let longitude = LONGITUDE_STEPS * (position.longitude.degrees() + 180.0);
    let [y1, y2, y3, y4] = to_base_91(latitude);
    let [x1, x2, x3, x4] = to_base_91(longitude);
    let table = symbol.table().compressed_byte();
    [table, y1, y2, y3, y4, x1, x2, x3, x4, symbol.code()]
}

/// Read a compressed position and symbol, whose last three bytes are still in
/// the rest.
///
/// # Errors
///
/// Returns [`AprsError::InvalidFormat`] when `body` has fewer than 10 bytes,
/// [`AprsError::InvalidCoordinates`] for bytes that are not base 91 and for a
/// place that is not on the earth, and the errors of
/// [`SymbolTable::from_compressed_byte`] and [`AprsSymbol::new`].
pub(crate) fn read_compressed(body: &[u8]) -> Result<Located<'_>, AprsError> {
    let ([table], rest) = take(body)?;
    let (latitude, rest) = take::<4>(rest)?;
    let (longitude, rest) = take::<4>(rest)?;
    let ([code], rest) = take(rest)?;
    let steps = |digits: &[u8]| from_base_91(digits).ok_or(AprsError::InvalidCoordinates);
    let position = Position::new(
        90.0 - f64::from(steps(latitude)?) / LATITUDE_STEPS,
        f64::from(steps(longitude)?) / LONGITUDE_STEPS - 180.0,
    )
    .map_err(|_| AprsError::InvalidCoordinates)?;
    Ok(Located {
        position,
        ambiguity: PositionAmbiguity::None,
        symbol: AprsSymbol::new(SymbolTable::from_compressed_byte(*table)?, *code)?,
        rest,
    })
}

fn take<const N: usize>(bytes: &[u8]) -> Result<(&[u8; N], &[u8]), AprsError> {
    bytes.split_first_chunk().ok_or(AprsError::InvalidFormat)
}

/// The four base-91 digits of a number of steps. A part of a step is dropped,
/// as in the example of the specification.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a coordinate is 0 to 68,566,680 steps from the edge, and 91^4 are 68,574,961"
)]
fn to_base_91(steps: f64) -> [u8; 4] {
    // In floating point a whole number of steps can come out just below it.
    let mut rest = (steps + 1e-6) as u32;
    let mut digits = [b'!'; 4];
    for digit in digits.iter_mut().rev() {
        *digit += (rest % 91) as u8;
        rest /= 91;
    }
    digits
}

/// The value of up to four base-91 digits, `!` to `{`, or `None` when a byte is
/// not one.
pub(crate) fn from_base_91(digits: &[u8]) -> Option<u32> {
    digits.iter().try_fold(0_u32, |value, byte| {
        let digit = matches!(byte, b'!'..=b'{').then(|| u32::from(byte - b'!'))?;
        value.checked_mul(91)?.checked_add(digit)
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn to_test_err<E: std::fmt::Debug>(error: E) -> TestCaseError {
        TestCaseError::fail(format!("{error:?}"))
    }

    /// What a reader finds at the start of `body`: the position with six
    /// decimals, the ambiguity, the symbol and the rest.
    fn read(body: &[u8]) -> Result<(String, PositionAmbiguity, AprsSymbol, &[u8]), AprsError> {
        let reader = if body.first().is_some_and(u8::is_ascii_digit) {
            read_uncompressed
        } else {
            read_compressed
        };
        let located = reader(body)?;
        Ok((
            located.position.to_string(),
            located.ambiguity,
            located.symbol,
            located.rest,
        ))
    }

    #[test]
    fn degrees_and_minutes_are_rounded_to_a_hundredth_of_a_minute() -> TestResult {
        for (latitude, longitude, expected) in [
            (49.058_333, -72.029_166, "4903.50N/07201.75W>"),
            (-33.856, 151.209, "3351.36S/15112.54E>"),
            (0.0, 0.0, "0000.00N/00000.00E>"),
            // Rounding carries into the degrees and never writes 60 minutes.
            (33.999_999, 97.999_983, "3400.00N/09800.00E>"),
            (89.999_999, 179.999_999, "9000.00N/18000.00E>"),
            (-90.0, -180.0, "9000.00S/18000.00W>"),
        ] {
            let position = Position::new(latitude, longitude)?;
            assert_eq!(
                uncompressed(position, AprsSymbol::CAR),
                expected,
                "{position}"
            );
        }
        Ok(())
    }

    #[test]
    fn degrees_and_minutes_are_read_with_what_follows_them() -> TestResult {
        for (body, position, table) in [
            ("4903.50N/07201.75W>text", "49.058333, -72.029167", '/'),
            ("3356.65S\\15113.72E>text", "-33.944167, 151.228667", '\\'),
            ("9000.00N918000.00E>text", "90.000000, 180.000000", '9'),
        ] {
            assert_eq!(
                read(body.as_bytes())?,
                (
                    position.to_owned(),
                    PositionAmbiguity::None,
                    AprsSymbol::from_chars(table, '>')?,
                    b"text".as_slice(),
                ),
                "{body}"
            );
        }
        Ok(())
    }

    #[test]
    fn digits_left_out_of_the_latitude_are_left_out_of_both() -> TestResult {
        for (body, position, ambiguity) in [
            (
                "4903.5 N/07201.75W-",
                "49.058333, -72.028333",
                PositionAmbiguity::OneDigit,
            ),
            (
                "4903.  N/07201.75W-",
                "49.050000, -72.016667",
                PositionAmbiguity::TwoDigits,
            ),
            (
                "490 .  N/0720 .  W-",
                "49.000000, -72.000000",
                PositionAmbiguity::ThreeDigits,
            ),
            (
                "49  .  N/072  .  W-",
                "49.000000, -72.000000",
                PositionAmbiguity::FourDigits,
            ),
        ] {
            let (found, spaces, ..) = read(body.as_bytes())?;
            assert_eq!((found.as_str(), spaces), (position, ambiguity), "{body}");
        }
        Ok(())
    }

    #[test]
    fn malformed_degrees_and_minutes_are_refused() {
        for (body, error) in [
            ("", AprsError::InvalidFormat),
            ("4903.50N/07201.75W", AprsError::InvalidFormat),
            // More than the earth has.
            ("9000.01N/07201.75W-", AprsError::InvalidCoordinates),
            ("4903.50N/18000.01W-", AprsError::InvalidCoordinates),
            ("4903.50N/36101.75W-", AprsError::InvalidCoordinates),
            // A minute has 60 seconds, and a degree 60 minutes.
            ("4960.00N/07201.75W-", AprsError::InvalidCoordinates),
            ("4903.50N/07260.00W-", AprsError::InvalidCoordinates),
            // A letter of the other direction, or in lower case.
            ("4903.50E/07201.75W-", AprsError::InvalidCoordinates),
            ("4903.50N/07201.75w-", AprsError::InvalidCoordinates),
            // Neither digits nor a point in its place.
            ("+903.50N/07201.75W-", AprsError::InvalidCoordinates),
            ("4903.50N/+7201.75W-", AprsError::InvalidCoordinates),
            ("4903,50N/07201.75W-", AprsError::InvalidCoordinates),
            // A digit behind one that is left out, or degrees left out.
            ("490 .50N/07201.75W-", AprsError::InvalidCoordinates),
            ("4 03.50N/07201.75W-", AprsError::InvalidCoordinates),
            // The longitude leaves out more than the latitude says, or less.
            ("4903.50N/07201.7 W-", AprsError::InvalidCoordinates),
            ("4903.5 N/07201.  W-", AprsError::InvalidCoordinates),
            ("4903.  N/07201.7 W-", AprsError::InvalidCoordinates),
        ] {
            assert_eq!(
                read_uncompressed(body.as_bytes()).map(|located| located.position),
                Err(error),
                "{body}"
            );
        }
    }

    #[test]
    fn the_compressed_example_of_the_specification_is_read_and_written() -> TestResult {
        // APRS 1.0.1 chapter 9: 49 degrees 30 minutes north, 72 degrees 45
        // minutes west.
        let body = b"/5L!!<*e7>7P[text";
        assert_eq!(
            read(body)?,
            (
                "49.500000, -72.750004".to_owned(),
                PositionAmbiguity::None,
                AprsSymbol::CAR,
                b"7P[text".as_slice(),
            ),
            "the example is read"
        );
        assert_eq!(
            compressed(Position::new(49.5, -72.75)?, AprsSymbol::CAR),
            *b"/5L!!<*e7>",
            "the example is written"
        );
        Ok(())
    }

    #[test]
    fn compressed_coordinates_reach_the_edges_of_the_earth_and_no_further() -> TestResult {
        for (latitude, longitude, expected) in
            [(90.0, -180.0, b"/!!!!!!!!>"), (-90.0, 180.0, b"/{{!!{{!!>")]
        {
            let position = Position::new(latitude, longitude)?;
            assert_eq!(
                compressed(position, AprsSymbol::CAR),
                *expected,
                "{position} is written"
            );
            assert_eq!(
                read_compressed(expected)?.position,
                position,
                "{position} is read"
            );
        }
        for (body, error) in [
            (b"/{{!\"{{!!>", AprsError::InvalidCoordinates),
            (b"/{{!!{{!\">", AprsError::InvalidCoordinates),
            // The bytes next to the 91 digits.
            (b"/5L! <*e7>", AprsError::InvalidCoordinates),
            (b"/5L!|<*e7>", AprsError::InvalidCoordinates),
        ] {
            assert_eq!(
                read_compressed(body).map(|located| located.position),
                Err(error),
                "{}",
                body.escape_ascii()
            );
        }
        assert_eq!(
            read_compressed(b"/5L!!<*e7").map(|located| located.position),
            Err(AprsError::InvalidFormat),
            "the last byte is missing"
        );
        Ok(())
    }

    #[test]
    fn base_91_counts_from_the_exclamation_mark_to_the_brace() {
        assert_eq!(to_base_91(0.0), *b"!!!!", "zero has the lowest digits");
        assert_eq!(to_base_91(91.0), *b"!!\"!", "91 is written");
        assert_eq!(from_base_91(b"!!\"!"), Some(91), "91 is read");
        assert_eq!(
            from_base_91(b"{{{{"),
            Some(91_u32.pow(4) - 1),
            "the brace is the highest digit"
        );
        assert_eq!(
            from_base_91(b"||||"),
            None,
            "the byte behind the brace is no digit"
        );
        assert_eq!(
            from_base_91(b" !!!"),
            None,
            "the byte in front of the exclamation mark is no digit"
        );
    }

    proptest! {
        /// A station that passes a position on does not move it.
        #[test]
        fn a_position_that_was_read_is_written_with_the_same_bytes(
            latitude in -90.0_f64..=90.0,
            longitude in -180.0_f64..=180.0,
        ) {
            let position = Position::new(latitude, longitude).map_err(to_test_err)?;

            let first = uncompressed(position, AprsSymbol::CAR);
            let read = read_uncompressed(first.as_bytes()).map_err(to_test_err)?;
            prop_assert!(position.distance_km(read.position) < 0.014, "{first}");
            prop_assert_eq!(
                uncompressed(read.position, read.symbol),
                first,
                "written without compression"
            );

            let first = compressed(position, AprsSymbol::CAR);
            let read = read_compressed(&first).map_err(to_test_err)?;
            prop_assert!(
                position.distance_km(read.position) < 0.001,
                "{}",
                first.escape_ascii()
            );
            prop_assert_eq!(
                compressed(read.position, read.symbol),
                first,
                "written with compression"
            );
        }
    }
}
