//! Received position reports.

use checked_newtype::checked_integer_traits;
use nmea_codec::Position;

use crate::coordinates::{read_compressed, read_uncompressed};
use crate::error::{AprsError, AprsWireTextField};
use crate::frequency::{FrequencyInfo, behind_extension, behind_mice_type};
use crate::mic_e::{MiceMessage, MiceTelemetry};
use crate::packet::{AprsDataExtension, AprsReportTimestamp, CourseSpeed, PositionAmbiguity};
use crate::text::{decode_wire_ascii, free_text, without_line_end};
use crate::units::{AprsSymbol, Course, Speed};
use crate::weather::AprsWeather;

/// A received position report, also the one in an object or item.
///
/// To send one, use a [`PositionReport`](crate::PositionReport).
///
/// ```
/// use aprs::AprsPosition;
///
/// let report = AprsPosition::from_bytes(b"!4903.50N/07201.75W>088/036Mobile")?;
/// assert_eq!(report.position().to_string(), "49.058333, -72.029167");
/// assert_eq!(report.course().map(|course| course.as_degrees()), Some(88));
/// assert_eq!(report.comment(), "088/036Mobile");
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsPosition {
    timestamp: Option<AprsReportTimestamp>,
    position: Position,
    symbol: AprsSymbol,
    /// Speed and course in front of the comment.
    motion: PositionMotion,
    comment: String,
    /// What `comment` says about the weather, if `symbol` is a weather station.
    weather: Option<AprsWeather>,
    /// The values in `comment`, with the altitude of a compressed position.
    extensions: AprsDataExtension,
    /// Whether `comment` is that of a Mic-E report.
    is_mice: bool,
    mice_message: Option<MiceMessage>,
    mice_altitude_m: Option<i32>,
    mice_telemetry: Option<MiceTelemetry>,
    ambiguity: PositionAmbiguity,
    compressed: Option<CompressedPositionData>,
}

/// The speed and course that a report has in front of its comment. A Mic-E
/// report can have one without the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PositionMotion {
    speed: Option<Speed>,
    course: Option<Course>,
}

impl PositionMotion {
    /// Put a speed and a course together, `None` for one that is not known.
    #[must_use]
    pub const fn new(speed: Option<Speed>, course: Option<Course>) -> Self {
        Self { speed, course }
    }
    /// Return the speed.
    #[must_use]
    pub const fn speed(self) -> Option<Speed> {
        self.speed
    }
    /// Return the course.
    #[must_use]
    pub const fn course(self) -> Option<Course> {
        self.course
    }
}

/// How far a station reaches, as a compressed position gives it: a number `s`
/// from 0 to 90 for 2 × 1.08^s miles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompressedRange(u8);
impl CompressedRange {
    /// Make a range of its number.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] above 90.
    pub const fn new(code: u8) -> Result<Self, AprsError> {
        if code <= 90 {
            Ok(Self(code))
        } else {
            Err(AprsError::InvalidFormat)
        }
    }
    /// Return the number, 0 to 90.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }
    /// Return the range in miles.
    #[must_use]
    pub fn miles(self) -> f64 {
        2.0 * 1.08_f64.powi(i32::from(self.0))
    }
}

checked_integer_traits!(CompressedRange, u8, code, AprsError);

/// The altitude in a compressed position: a number `n` from 0 to 8,280 for
/// 1.002^n feet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompressedAltitude(u16);
impl CompressedAltitude {
    /// Make an altitude of its number.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] above 8,280.
    pub const fn new(exponent: u16) -> Result<Self, AprsError> {
        if exponent <= 8280 {
            Ok(Self(exponent))
        } else {
            Err(AprsError::InvalidFormat)
        }
    }
    /// Return the number, 0 to 8,280.
    #[must_use]
    pub const fn exponent(self) -> u16 {
        self.0
    }
    /// Return the altitude in feet.
    #[must_use]
    pub fn feet(self) -> f64 {
        1.002_f64.powi(i32::from(self.0))
    }
}

checked_integer_traits!(CompressedAltitude, u16, exponent, AprsError);

/// What the last three characters of a compressed position say (APRS 1.0.1
/// chapter 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressedPositionData {
    /// Nothing.
    None,
    /// The course and speed.
    CourseSpeed(CourseSpeed),
    /// How far the station reaches.
    RadioRange(CompressedRange),
    /// The altitude.
    Altitude(CompressedAltitude),
}

impl AprsPosition {
    /// Make a report with a position, a symbol and nothing else.
    pub(crate) fn new(position: Position, symbol: AprsSymbol) -> Self {
        Self {
            timestamp: None,
            position,
            symbol,
            motion: PositionMotion::default(),
            comment: String::new(),
            weather: None,
            extensions: AprsDataExtension::default(),
            is_mice: false,
            mice_message: None,
            mice_altitude_m: None,
            mice_telemetry: None,
            ambiguity: PositionAmbiguity::None,
            compressed: None,
        }
    }
    /// Read the information of a position report: `!` or `=`, or `/` or `@` with
    /// a time, then a position in degrees and minutes or a compressed one (APRS
    /// 1.0.1 chapters 8 and 9).
    ///
    /// [`Self::from_mice_bytes`] reads a Mic-E report.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] for another first character and for
    /// a report that ends too early, [`AprsError::InvalidTimestamp`],
    /// [`AprsError::InvalidCoordinates`], [`AprsError::InvalidSymbolTable`] and
    /// [`AprsError::InvalidSymbol`] for these parts, and
    /// [`AprsError::InvalidTextByte`] for a time that is not ASCII.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        let (kind, body) = without_line_end(info)
            .split_first()
            .ok_or(AprsError::InvalidFormat)?;
        match kind {
            b'!' | b'=' => Self::from_body(body),
            b'/' | b'@' => {
                let (timestamp, body) = body
                    .split_first_chunk::<7>()
                    .ok_or(AprsError::InvalidFormat)?;
                let timestamp = decode_wire_ascii(AprsWireTextField::PositionTimestamp, timestamp)?;
                let timestamp = timestamp.parse()?;
                let mut position = Self::from_body(body)?;
                position.timestamp = Some(timestamp);
                Ok(position)
            }
            _ => Err(AprsError::InvalidFormat),
        }
    }
    /// Read the position, symbol and comment at the end of a position, object
    /// or item report. A digit begins one in degrees and minutes, anything else
    /// a compressed one.
    pub(crate) fn from_body(body: &[u8]) -> Result<Self, AprsError> {
        if body.first().is_some_and(u8::is_ascii_digit) {
            parse_uncompressed_body(body)
        } else {
            parse_compressed_body(body)
        }
    }
    /// Return where the station, object or item is, with the digits of a
    /// [`DaoExtension`] in the comment.
    ///
    /// A report can [leave out digits](Self::ambiguity). They are zeros here,
    /// which is the corner of the area that is nearest to the equator and the
    /// prime meridian.
    ///
    /// [`DaoExtension`]: crate::DaoExtension
    #[must_use]
    pub fn position(&self) -> Position {
        match (self.ambiguity, self.extensions.dao()) {
            (PositionAmbiguity::None, Some(extension)) => extension.refine(self.position),
            _ => self.position,
        }
    }
    /// Return the symbol that a map shows there.
    #[must_use]
    pub const fn symbol(&self) -> AprsSymbol {
        self.symbol
    }
    /// Return the time in a `/` or `@` report.
    #[must_use]
    pub const fn timestamp(&self) -> Option<AprsReportTimestamp> {
        self.timestamp
    }
    /// Return the speed and course that stand in front of the comment, which
    /// compressed and Mic-E reports can have.
    ///
    /// A compressed report of a weather station has the wind there, which is
    /// part of [`Self::weather`] alone.
    #[must_use]
    pub const fn motion(&self) -> PositionMotion {
        self.motion
    }
    /// Return the speed: that of [`Self::motion`], or else the one at the start
    /// of the comment. It is not the speed of the wind.
    #[must_use]
    pub fn speed(&self) -> Option<Speed> {
        self.motion
            .speed
            .or_else(|| self.extensions.course_speed().map(CourseSpeed::speed))
    }
    /// Return the course: that of [`Self::motion`], or else the one at the start
    /// of the comment. It is not the direction of the wind.
    #[must_use]
    pub fn course(&self) -> Option<Course> {
        self.motion
            .course
            .or_else(|| self.extensions.course_speed().map(CourseSpeed::course))
    }
    /// Return the text behind the position, with all of the values that
    /// [`Self::extensions`] and [`Self::weather`] read from it.
    ///
    /// Many radios send a Mic-E report with characters around the text that
    /// stand for their model, for example `` `Mobile_0 ``. They are part of it
    /// here (APRS 1.2, chapter 10).
    #[must_use]
    pub fn comment(&self) -> &str {
        &self.comment
    }
    /// Return the weather, if the symbol is a weather station (`_`) and there is
    /// a [measurement](AprsWeather) behind the position.
    ///
    /// A compressed position can have the wind in the place of its course and
    /// speed. It is part of the weather here, in whole miles per hour.
    #[must_use]
    pub const fn weather(&self) -> Option<&AprsWeather> {
        self.weather.as_ref()
    }
    /// Return the frequency that the comment announces.
    ///
    /// It can stand behind the course and speed or another data extension, and
    /// behind the characters that a Mic-E report has in front of its text.
    #[must_use]
    pub fn frequency(&self) -> Option<FrequencyInfo> {
        FrequencyInfo::from_text(self.free_comment())
    }
    /// The comment behind the values that it can begin with.
    pub(crate) fn free_comment(&self) -> &str {
        if self.is_mice {
            behind_mice_type(&self.comment)
        } else {
            behind_extension(&self.comment)
        }
    }
    /// Return the values in the comment. The altitude of a compressed position
    /// is among them, rounded to a foot. The wind of a weather station is not.
    #[must_use]
    pub const fn extensions(&self) -> &AprsDataExtension {
        &self.extensions
    }
    /// Return how many digits of the position the report leaves out.
    #[must_use]
    pub const fn ambiguity(&self) -> PositionAmbiguity {
        self.ambiguity
    }
    /// Return what the last three characters of a compressed position say, or
    /// `None` for a position in another form. The course and speed of a weather
    /// station are those of the wind.
    #[must_use]
    pub const fn compressed_data(&self) -> Option<CompressedPositionData> {
        self.compressed
    }
    /// Return the message of a Mic-E report.
    #[must_use]
    pub const fn mice_message(&self) -> Option<MiceMessage> {
        self.mice_message
    }
    /// Return the altitude of a Mic-E report in meters.
    #[must_use]
    pub const fn mice_altitude_m(&self) -> Option<i32> {
        self.mice_altitude_m
    }
    /// Return the telemetry of a Mic-E report. A report with telemetry has no
    /// comment.
    #[must_use]
    pub const fn mice_telemetry(&self) -> Option<MiceTelemetry> {
        self.mice_telemetry
    }
    /// Replace [`Self::motion`], and drop the course and speed of a compressed
    /// position.
    #[must_use]
    pub(crate) const fn with_motion(mut self, motion: PositionMotion) -> Self {
        self.motion = motion;
        if matches!(
            self.compressed,
            Some(CompressedPositionData::CourseSpeed(_))
        ) {
            self.compressed = None;
        }
        self
    }
    /// Replace the comment and read its values. The altitude of a compressed
    /// position stays.
    pub(crate) fn with_comment(mut self, comment: &[u8]) -> Self {
        self.comment = free_text(comment);
        let mut extensions = AprsDataExtension::from_comment(&self.comment);
        if let Some(CompressedPositionData::Altitude(altitude)) = self.compressed {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the checked exponent is at most 8280; rounded 1.002^8280 feet fits i32"
            )]
            {
                extensions = extensions.with_altitude(altitude.feet().round() as i32);
            }
        }
        // A weather station has the wind where others have course and speed.
        self.weather = if self.symbol.is_weather_station() {
            extensions = extensions.without_course_speed();
            let wind = match self.compressed {
                Some(CompressedPositionData::CourseSpeed(wind)) => Some(wind),
                _ => None,
            };
            AprsWeather::from_position_report(wind, &self.comment)
        } else {
            None
        };
        self.extensions = extensions;
        self
    }
    pub(crate) const fn with_mice(
        mut self,
        message: Option<MiceMessage>,
        altitude: Option<i32>,
        telemetry: Option<MiceTelemetry>,
        ambiguity: PositionAmbiguity,
    ) -> Self {
        self.is_mice = true;
        self.mice_message = message;
        self.mice_altitude_m = altitude;
        self.mice_telemetry = telemetry;
        self.ambiguity = ambiguity;
        self
    }
}

/// Read a position and symbol in degrees and minutes, and a comment.
fn parse_uncompressed_body(body: &[u8]) -> Result<AprsPosition, AprsError> {
    let located = read_uncompressed(body)?;
    let mut position =
        AprsPosition::new(located.position, located.symbol).with_comment(located.rest);
    position.ambiguity = located.ambiguity;
    Ok(position)
}

/// Read a compressed position and symbol, the three bytes `csT` and a comment.
fn parse_compressed_body(body: &[u8]) -> Result<AprsPosition, AprsError> {
    let located = read_compressed(body)?;
    let (&[cs, s, t], comment) = located
        .rest
        .split_first_chunk()
        .ok_or(AprsError::InvalidFormat)?;
    let compressed = decode_compressed_tail(cs, s, t)?;
    let mut position = AprsPosition::new(located.position, located.symbol);
    position.compressed = Some(compressed);
    if let CompressedPositionData::CourseSpeed(motion) = compressed
        && !located.symbol.is_weather_station()
    {
        position.motion = PositionMotion::new(Some(motion.speed()), Some(motion.course()));
    }
    Ok(position.with_comment(comment))
}

/// Read the last three characters of a compressed position (APRS 1.0.1 chapter
/// 9).
fn decode_compressed_tail(cs: u8, s: u8, t: u8) -> Result<CompressedPositionData, AprsError> {
    if cs == b' ' {
        return Ok(CompressedPositionData::None);
    }
    if !(b'!'..=b'{').contains(&cs) || !(b'!'..=b'{').contains(&s) || !(b'!'..=b'`').contains(&t) {
        return Err(AprsError::InvalidFormat);
    }
    // Bits 3 and 4 of `t` name the GPS sentence behind the position, which
    // decides what `cs` and `s` are.
    let t_val = t - 33;
    let type_bits = (t_val >> 3) & 0x03;
    match type_bits {
        // Other sources, GLL and RMC: a radio range behind `{`, else the course
        // in steps of 4 degrees and a speed of 1.08^s - 1 knots.
        0 | 1 | 3 => {
            if cs == b'{' {
                return Ok(CompressedPositionData::RadioRange(CompressedRange::new(
                    s - b'!',
                )?));
            }
            let c = cs - 33;
            let s_val = s - 33;
            let speed = Speed::from_knots(1.08_f64.powi(i32::from(s_val)) - 1.0)?;
            let course_deg = u16::from(c) * 4;
            Ok(CompressedPositionData::CourseSpeed(CourseSpeed::new(
                Course::new(course_deg)?,
                speed,
            )))
        }
        // GGA: the altitude, a number of two base-91 digits.
        2 => Ok(CompressedPositionData::Altitude(CompressedAltitude::new(
            u16::from(cs - b'!') * 91 + u16::from(s - b'!'),
        )?)),
        _ => unreachable!("two-bit source has four alternatives"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::TimestampError;
    use crate::units::{Fahrenheit, SymbolOverlay, SymbolTable};
    use crate::weather::{ThreeDigitWeatherValue, WindDirection};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_report_has_a_position_a_symbol_and_a_comment() -> TestResult {
        for (info, position, symbol, comment) in [
            (
                b"!4903.50N/07201.75W-Test comment".as_slice(),
                "49.058333, -72.029167",
                AprsSymbol::HOUSE,
                "Test comment",
            ),
            (
                b"=3356.65S/15113.72E>",
                "-33.944167, 151.228667",
                AprsSymbol::CAR,
                "",
            ),
            (
                b"!/%Ztl'&XW> sTcompressed",
                "80.827801, -156.016917",
                AprsSymbol::CAR,
                "compressed",
            ),
        ] {
            let report = AprsPosition::from_bytes(info)?;
            assert_eq!(report.position().to_string(), position, "{report:?}");
            assert_eq!(report.symbol(), symbol, "{report:?}");
            assert_eq!(report.comment(), comment, "{report:?}");
            assert_eq!(report.timestamp(), None, "{report:?}");
            assert_eq!(report.ambiguity(), PositionAmbiguity::None, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn a_report_can_have_the_time_of_its_position() -> TestResult {
        let utc = AprsReportTimestamp::day_hour_minute_utc(9, 23, 45)?;
        let local = AprsReportTimestamp::day_hour_minute_local(11, 0, 0)?;
        for (info, timestamp, position) in [
            (
                b"@092345z4903.50N/07201.75W-".as_slice(),
                utc,
                "49.058333, -72.029167",
            ),
            (
                b"/110000/4903.50N/07201.75W-",
                local,
                "49.058333, -72.029167",
            ),
            (b"@092345z/%Ztl'&XW> sT", utc, "80.827801, -156.016917"),
        ] {
            let report = AprsPosition::from_bytes(info)?;
            assert_eq!(report.timestamp(), Some(timestamp), "{report:?}");
            assert_eq!(report.position().to_string(), position, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn a_malformed_report_is_refused_with_its_reason() {
        let timestamp = |index, byte| AprsError::InvalidTextByte {
            field: AprsWireTextField::PositionTimestamp,
            index,
            byte,
        };
        for (info, error) in [
            (b"".as_slice(), AprsError::InvalidFormat),
            (b"!", AprsError::InvalidFormat),
            (b"!short", AprsError::InvalidFormat),
            (b"!4903.50N/07201.75W", AprsError::InvalidFormat),
            (b"!/5L!!<*e7> s", AprsError::InvalidFormat),
            (b"X4903.50N/07201.75W-", AprsError::InvalidFormat),
            (b"!4960.00N/07201.75W-", AprsError::InvalidCoordinates),
            (b"!/{{{{<*e7>7P[", AprsError::InvalidCoordinates),
            (b"/09234", AprsError::InvalidFormat),
            (
                b"/092345X4903.50N/07201.75W-",
                AprsError::InvalidTimestamp(TimestampError::UnknownSuffix),
            ),
            (
                b"@09A345z/%Ztl'&XW> sT",
                AprsError::InvalidTimestamp(TimestampError::NonDecimal),
            ),
            (
                b"/002345z4903.50N/07201.75W-",
                AprsError::InvalidTimestamp(TimestampError::Day),
            ),
            (
                b"@092445z/%Ztl'&XW> sT",
                AprsError::InvalidTimestamp(TimestampError::Hour),
            ),
            (b"/09\xFF345z4903.50N/07201.75W-", timestamp(2, 0xFF)),
            (b"@09234\x80z/%Ztl'&XW> sT", timestamp(5, 0x80)),
        ] {
            assert_eq!(
                AprsPosition::from_bytes(info),
                Err(error),
                "{}",
                info.escape_ascii()
            );
        }
    }

    #[test]
    fn a_report_says_how_many_digits_it_leaves_out() -> TestResult {
        let report = AprsPosition::from_bytes(b"!490 .  N/07201.75W-")?;
        assert_eq!(
            report.ambiguity(),
            PositionAmbiguity::ThreeDigits,
            "three digits are spaces"
        );
        assert_eq!(
            report.position().to_string(),
            "49.000000, -72.000000",
            "both coordinates leave them out"
        );
        Ok(())
    }

    #[test]
    fn a_precision_extension_in_the_comment_belongs_to_the_position() -> TestResult {
        for (info, position) in [
            (
                b"!4903.50N/07201.75W-no more digits".as_slice(),
                "49.058333, -72.029167",
            ),
            (b"!4903.50N/07201.75W-two!W55!", "49.058417, -72.029250"),
            // Digits behind others that are left out say nothing.
            (b"!4903.  N/07201.  W-two!W55!", "49.050000, -72.016667"),
        ] {
            let report = AprsPosition::from_bytes(info)?;
            assert_eq!(report.position().to_string(), position, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn a_compressed_position_has_motion_or_range_or_altitude_or_nothing() -> TestResult {
        let rmc = AprsPosition::from_bytes(b"=/5L!!<*e7>7P[")?;
        assert_eq!(rmc.course().map(Course::as_degrees), Some(88));
        assert!(
            (rmc.speed().ok_or("RMC speed")?.as_knots() - (1.08_f64.powi(47) - 1.0)).abs() < 1e-12
        );
        let range = AprsPosition::from_bytes(b"=/5L!!<*e7>{?!")?;
        assert!(range.course().is_none());
        assert!(range.speed().is_none());
        let Some(CompressedPositionData::RadioRange(range)) = range.compressed_data() else {
            return Err("radio range missing".into());
        };
        assert_eq!(range.code(), 30);
        assert!(2.0_f64.mul_add(-1.08_f64.powi(30), range.miles()).abs() < 1e-12);
        let altitude = AprsPosition::from_bytes(b"=/5L!!<*e7OS]S")?;
        assert_eq!(altitude.extensions().altitude_feet(), Some(10_005));
        assert!(altitude.course().is_none());
        let no_data = AprsPosition::from_bytes(b"=/5L!!<*e7> sT")?;
        assert!(no_data.course().is_none());
        assert!(no_data.speed().is_none());
        assert_eq!(
            no_data.compressed_data(),
            Some(CompressedPositionData::None)
        );
        Ok(())
    }

    #[test]
    fn a_compressed_position_with_bytes_out_of_range_is_refused() -> TestResult {
        for tail in [b"~P[", b"7 [", b"7P~", b"7Pa"] {
            let mut packet = b"=/5L!!<*e7>".to_vec();
            packet.extend_from_slice(tail);
            assert_eq!(
                AprsPosition::from_bytes(&packet),
                Err(AprsError::InvalidFormat),
                "{}",
                tail.escape_ascii()
            );
        }
        let north_stationary = AprsPosition::from_bytes(b"=/5L!!<*e7>!!!")?;
        assert_eq!(north_stationary.course().map(Course::as_degrees), Some(0));
        assert_eq!(north_stationary.speed().map(Speed::as_knots), Some(0.0));
        let lowest = AprsPosition::from_bytes(b"=/5L!!<*e7>!!1")?;
        assert_eq!(lowest.extensions().altitude_feet(), Some(1), "1.002^0 feet");
        Ok(())
    }

    #[test]
    fn an_overlay_is_a_digit_or_a_capital_letter_also_when_compressed() -> TestResult {
        for byte in u8::MIN..=u8::MAX {
            let accepted = byte.is_ascii_digit() || byte.is_ascii_uppercase();
            assert_eq!(
                SymbolOverlay::new(byte).is_ok(),
                accepted,
                "overlay byte {byte}"
            );
            if accepted {
                let table = SymbolTable::try_from(byte)?;
                assert_eq!(
                    SymbolTable::from_compressed_byte(table.compressed_byte())?,
                    table
                );
                let mut packet = b"=/5L!!<*e7>   ".to_vec();
                *packet.get_mut(1).ok_or("table selector")? = table.compressed_byte();
                assert_eq!(
                    AprsPosition::from_bytes(&packet)?.symbol().table_char(),
                    char::from(byte)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn parse_position_populates_extensions_from_comment() -> TestResult {
        let info = b"!3515.00N/09745.00W>088/036/A=001234hello";
        let pos = AprsPosition::from_bytes(info)?;
        let motion = pos
            .extensions()
            .course_speed()
            .ok_or("course/speed extension")?;
        assert_eq!(motion.course().as_degrees(), 88);
        assert!((motion.speed().as_knots() - 36.0).abs() < f64::EPSILON);
        assert_eq!(pos.extensions().altitude_feet(), Some(1234));
        assert_eq!(pos.speed().map(Speed::as_knots), Some(36.0));
        assert_eq!(pos.course().map(Course::as_degrees), Some(88));
        Ok(())
    }

    #[test]
    fn a_weather_station_has_the_wind_in_place_of_speed_and_course() -> TestResult {
        for info in [
            b"!3515.00N/09745.00W_088/042g005t077Garden".as_slice(),
            // 36.2 knots are 42 miles per hour.
            b"=/5L!!<*e7_7P[g005t077Garden",
        ] {
            let report = AprsPosition::from_bytes(info)?;
            let weather = report.weather().ok_or("no weather")?;
            assert_eq!(
                weather.wind_direction(),
                Some(WindDirection::new(88)?),
                "{report:?}"
            );
            assert_eq!(
                weather.wind_speed(),
                Some(ThreeDigitWeatherValue::new(42)?),
                "{report:?}"
            );
            assert_eq!(
                weather.temperature(),
                Some(Fahrenheit::new(77)?),
                "{report:?}"
            );
            assert_eq!(report.speed(), None, "{report:?}");
            assert_eq!(report.course(), None, "{report:?}");
            assert_eq!(report.motion(), PositionMotion::default(), "{report:?}");
            assert_eq!(report.extensions().course_speed(), None, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn only_a_weather_station_with_a_measurement_has_weather() -> TestResult {
        for info in [
            b"!3515.00N/09745.00W>088/036g005t077".as_slice(),
            b"!3515.00N/09745.00W_Garden",
            b"=/5L!!<*e7_ sTGarden",
        ] {
            let report = AprsPosition::from_bytes(info)?;
            assert_eq!(report.weather(), None, "{report:?}");
        }
        Ok(())
    }

    #[test]
    fn a_position_is_not_refused_for_its_weather() -> TestResult {
        for comment in [
            "220/004g0x5t077",
            "220/004t077g005t078",
            "999/004g005",
            "220/004g005t077h5",
        ] {
            let info = format!("!3515.00N/09745.00W_{comment}");
            let report = AprsPosition::from_bytes(info.as_bytes())?;
            assert_eq!(report.position().to_string(), "35.250000, -97.750000");
            assert_eq!(report.comment(), comment, "{report:?}");
            let weather = report.weather().ok_or("no weather")?;
            assert_eq!(
                weather.wind_speed(),
                Some(ThreeDigitWeatherValue::new(4)?),
                "{report:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_changed_position_has_no_values_of_the_old_one() -> TestResult {
        let position = AprsPosition::from_bytes(b"=/5L!!<*e7>7P[")?;
        let changed =
            position.with_motion(PositionMotion::new(Some(Speed::from_knots(1.5)?), None));
        assert_eq!(changed.compressed_data(), None);
        assert_eq!(changed.speed().map(Speed::as_knots), Some(1.5));
        let weather = AprsPosition::new(Position::new(0.0, 0.0)?, AprsSymbol::WEATHER)
            .with_comment(b"090/010g015t072");
        assert!(weather.weather().is_some());
        let weather = weather.with_comment(b"plain text");
        assert!(weather.weather().is_none());
        assert!(weather.extensions().course_speed().is_none());
        Ok(())
    }

    #[test]
    fn compressed_values_reach_their_last_code() -> TestResult {
        assert_eq!(CompressedRange::new(90)?.code(), 90);
        assert!(CompressedRange::new(91).is_err());
        let highest = CompressedAltitude::new(8280)?;
        assert!(highest.feet().is_finite());
        assert!(CompressedAltitude::new(8281).is_err());
        assert_eq!(
            decode_compressed_tail(b'{', b'{', b'1')?,
            CompressedPositionData::Altitude(highest),
            "`{{` is the last digit"
        );
        assert_eq!(
            decode_compressed_tail(b' ', 0, 255)?,
            CompressedPositionData::None
        );
        Ok(())
    }
}
