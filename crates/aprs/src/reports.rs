//! What a station can send, and the addresses of its packets.

use ax25_codec::{Ax25Address, DigipeaterPath};
use nmea_codec::Position;

use crate::coordinates::Angle;
use crate::{
    AprsError, AprsReportTimestamp, AprsSymbol, AprsWeather, AprsWeatherTimestamp, Course,
    ItemName, MiceMessage, MiceSpeed, MiceStatusText, ObjectName, PositionReportText, ReportState,
    TelemetryAnalogValue, TelemetryBits, TelemetryComment, TelemetrySequence, Tocall,
    WeatherComment,
};

/// Who sends a packet, with which program, and over which digipeaters.
///
/// Each of its methods makes one packet and uses the header up. Clone it to
/// send more. [`MiceReport`] makes its packet without a header.
///
/// ```
/// use aprs::{AprsFrameHeader, StatusText, standard_path};
///
/// let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.status(&StatusText::new("Monitoring")?);
/// assert_eq!(packet.information(), b">Monitoring");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsFrameHeader {
    pub(crate) source: Ax25Address,
    pub(crate) tocall: Tocall,
    pub(crate) path: DigipeaterPath,
}

impl AprsFrameHeader {
    /// Make a header of the address of the station, the name of the program and
    /// the path.
    #[must_use]
    pub const fn new(source: Ax25Address, tocall: Tocall, path: DigipeaterPath) -> Self {
        Self {
            source,
            tocall,
            path,
        }
    }
    /// Return the address of the station.
    #[must_use]
    pub const fn source(&self) -> &Ax25Address {
        &self.source
    }
    /// Return the name of the program, which is the destination of the packet.
    #[must_use]
    pub const fn tocall(&self) -> &Tocall {
        &self.tocall
    }
    /// Return the path.
    #[must_use]
    pub const fn path(&self) -> &DigipeaterPath {
        &self.path
    }
}

/// Return the path `WIDE1-1,WIDE2-1`, which APRS recommends to stations on the
/// move.
///
/// The first digipeater that hears the packet repeats it, and one with a wide
/// coverage repeats it once more.
#[must_use]
pub fn standard_path() -> DigipeaterPath {
    "WIDE1-1,WIDE2-1"
        .parse()
        .unwrap_or_else(|_| unreachable!("two valid AX.25 addresses are a path"))
}

/// A position to send, in degrees and minutes. An [`ObjectReport`] and an
/// [`ItemReport`] have one too.
///
/// ```
/// use aprs::{AprsFrameHeader, AprsSymbol, PositionReport, standard_path};
/// use nmea_codec::Position;
///
/// let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.position_report(&PositionReport {
///     position: Position::new(49.058333, -72.029167)?,
///     symbol: AprsSymbol::CAR,
///     comment: "Mobile".parse()?,
/// });
/// assert_eq!(packet.information(), b"!4903.50N/07201.75W>Mobile");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionReport {
    /// The place, sent to a hundredth of a minute.
    pub position: Position,
    /// The symbol that a map shows there.
    pub symbol: AprsSymbol,
    /// The text behind the symbol.
    pub comment: PositionReportText,
}

/// The position of something else than the station to send, with a name and the
/// time of the observation: a storm, a race, a repeater.
///
/// ```
/// use aprs::{
///     AprsFrameHeader, AprsReportTimestamp, AprsSymbol, ObjectReport, PositionReport, ReportState,
///     standard_path,
/// };
/// use nmea_codec::Position;
///
/// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.object(&ObjectReport {
///     name: "AID 1".parse()?,
///     state: ReportState::Live,
///     timestamp: AprsReportTimestamp::day_hour_minute_utc(9, 23, 45)?,
///     report: PositionReport {
///         position: Position::new(49.058333, -72.029167)?,
///         symbol: AprsSymbol::HOUSE,
///         comment: "First aid".parse()?,
///     },
/// });
/// assert_eq!(packet.information(), b";AID 1    *092345z4903.50N/07201.75W-First aid");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectReport {
    /// The name.
    pub name: ObjectName,
    /// Whether the object is there or withdrawn.
    pub state: ReportState,
    /// The time of the observation.
    pub timestamp: AprsReportTimestamp,
    /// Where the object is, its symbol and text.
    pub report: PositionReport,
}

/// The position of something else than the station to send, with a name and
/// without a time.
///
/// ```
/// use aprs::{AprsFrameHeader, AprsSymbol, ItemReport, PositionReport, ReportState};
/// use aprs::standard_path;
/// use nmea_codec::Position;
///
/// let item = ItemReport {
///     name: "Finish".parse()?,
///     state: ReportState::Live,
///     report: PositionReport {
///         position: Position::new(49.058333, -72.029167)?,
///         symbol: AprsSymbol::HOUSE,
///         comment: "Water here".parse()?,
///     },
/// };
/// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.item(&item);
/// assert_eq!(packet.information(), b")Finish!4903.50N/07201.75W-Water here");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemReport {
    /// The name.
    pub name: ItemName,
    /// Whether the item is there or withdrawn.
    pub state: ReportState,
    /// Where the item is, its symbol and text.
    pub report: PositionReport,
}

/// A weather report to send, without a position but with the time of the
/// measurement.
///
/// Such a station sends its position in another packet. Most stations send
/// both in one: [`AprsFrameHeader::position_weather`].
///
/// ```
/// use aprs::{
///     AprsFrameHeader, AprsWeather, AprsWeatherTimestamp, Fahrenheit, WeatherReport,
///     standard_path,
/// };
///
/// let mut weather = AprsWeather::new();
/// weather.set_temperature(Some(Fahrenheit::new(72)?));
/// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.weather(&WeatherReport {
///     timestamp: AprsWeatherTimestamp::month_day_hour_minute_utc(10, 9, 23, 45)?,
///     weather,
///     comment: "Garden".parse()?,
/// });
/// assert_eq!(packet.information(), b"_10092345c...s...g...t072Garden");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherReport {
    /// The time of the measurement.
    pub timestamp: AprsWeatherTimestamp,
    /// What was measured.
    pub weather: AprsWeather,
    /// The text behind the measurements, often the kind of the station.
    pub comment: WeatherComment,
}

/// A telemetry report to send: the readings of five analog and eight digital
/// channels.
///
/// Receivers know what they mean from the four messages that
/// [`AprsFrameHeader::telemetry_parm`] and the methods behind it make.
///
/// ```
/// use aprs::{
///     AprsFrameHeader, TelemetryAnalogValue, TelemetryBits, TelemetryReport, TelemetrySequence,
///     standard_path,
/// };
///
/// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
/// let packet = header.telemetry(&TelemetryReport {
///     sequence: TelemetrySequence::new(5)?,
///     analog: [TelemetryAnalogValue::new(199)?; 5],
///     digital: TelemetryBits::new(0b1010_0000),
///     comment: "Pump 1".parse()?,
/// });
/// assert_eq!(packet.information(), b"T#005,199,199,199,199,199,10100000Pump 1");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryReport {
    /// The number of the report.
    pub sequence: TelemetrySequence,
    /// The readings of the analog channels 1 to 5.
    pub analog: [TelemetryAnalogValue; 5],
    /// The states of the digital channels.
    pub digital: TelemetryBits,
    /// The text behind the readings.
    pub comment: TelemetryComment,
}

/// A Mic-E report to send: position, speed, course, message and text in one
/// short packet.
///
/// ```
/// use aprs::{AprsSymbol, Course, MiceMessage, MiceReport, MiceSpeed, standard_path};
/// use nmea_codec::Position;
///
/// let report = MiceReport::new(
///     Position::new(49.058333, -72.029167)?,
///     MiceSpeed::new(20)?,
///     Course::new(90)?,
///     AprsSymbol::CAR,
///     "Mobile".parse()?,
/// )?
/// .with_message(MiceMessage::EnRoute);
/// let packet = report.to_packet("N0CALL-7".parse()?, standard_path());
/// // The destination is the latitude and the message.
/// assert_eq!(packet.header.destination.to_string(), "TY0S5P");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "MicEncoder")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiceReport {
    pub(crate) position: Position,
    pub(crate) speed: MiceSpeed,
    pub(crate) course: Course,
    pub(crate) message: MiceMessage,
    pub(crate) symbol: AprsSymbol,
    pub(crate) status_text: MiceStatusText,
}

impl MiceReport {
    /// Make a report with the message [`MiceMessage::OffDuty`].
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::UnrepresentableMiceLongitude`] for a longitude that
    /// is 180 degrees when it is rounded to a hundredth of a minute. Mic-E ends
    /// at 179 degrees.
    pub fn new(
        position: Position,
        speed: MiceSpeed,
        course: Course,
        symbol: AprsSymbol,
        status_text: MiceStatusText,
    ) -> Result<Self, AprsError> {
        let [_, longitude] = Angle::pair(position);
        if longitude.degrees >= 180 {
            return Err(AprsError::UnrepresentableMiceLongitude);
        }
        Ok(Self {
            position,
            speed,
            course,
            message: MiceMessage::OffDuty,
            symbol,
            status_text,
        })
    }
    /// Set the message.
    #[must_use]
    pub const fn with_message(mut self, message: MiceMessage) -> Self {
        self.message = message;
        self
    }
    /// Return the position. The packet has it to a hundredth of a minute.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }
    /// Return the speed.
    #[must_use]
    pub const fn speed(&self) -> MiceSpeed {
        self.speed
    }
    /// Return the course.
    #[must_use]
    pub const fn course(&self) -> Course {
        self.course
    }
    /// Return the message.
    #[must_use]
    pub const fn message(&self) -> MiceMessage {
        self.message
    }
    /// Return the symbol.
    #[must_use]
    pub const fn symbol(&self) -> AprsSymbol {
        self.symbol
    }
    /// Return the text.
    #[must_use]
    pub const fn status_text(&self) -> &MiceStatusText {
        &self.status_text
    }
}
