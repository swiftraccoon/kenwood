#![doc = include_str!("../README.md")]

// Only the files in `tests` use it.
#[cfg(test)]
use proptest as _;

pub use digipeater::{
    DigiAction, Digipeater, DigipeaterAlias, DigipeaterAliasError, DigipeaterAliases,
    DigipeaterLimits, DigipeaterQueue,
};
pub use error::{AprsError, AprsWireTextField};
pub use item::{AprsItem, AprsObject, ReportState};
pub use message::{
    AnnouncementLetter, AprsMessage, BulletinAddressee, BulletinGroup, BulletinNumber,
    DirectMessageAddressee, MessageControl, MessageValueError,
};
pub use messenger::{
    AprsMessenger, INCOMING_DEDUP_WINDOW, MAX_ATTEMPTS, MessengerConfig, RETRY_INTERVAL,
};
pub use mic_e::{MiceMessage, MiceTelemetry};
pub use packet::{
    AprsData, AprsDataExtension, AprsReportTimestamp, AprsReportTimestampFormat,
    AprsWeatherTimestamp, CourseSpeed, DaoDatum, DaoExtension, DaoPrecision, ExperimentId,
    MaidenheadGrid, MessageKind, Phg, PhgDirectivity, PositionAmbiguity, RawGps, RawWeatherFormat,
    ThirdPartyPacket, TimestampError,
};
pub use position::{
    AprsPosition, CompressedAltitude, CompressedPositionData, CompressedRange, PositionMotion,
};
pub use query::{AprsQuery, QueryArea, QueryText};
pub use reports::{
    AprsFrameHeader, ItemReport, MiceReport, ObjectReport, PositionReport, TelemetryReport,
    WeatherReport, standard_path,
};
pub use smart_beaconing::{
    BeaconReason, BeaconState, SmartBeaconing, SmartBeaconingConfig, SmartBeaconingConfigError,
    SmartBeaconingParameters,
};
pub use station_list::{StationEntry, StationIter, StationList, StationRadius, StationRadiusError};
pub use status::{AprsStatus, AprsStatusTimestamp};
pub use telemetry::{
    AprsTelemetry, TelemetryAnalogValue, TelemetryBits, TelemetryChannel, TelemetryComment,
    TelemetryDefinition, TelemetryEquation, TelemetryEquationCoefficients, TelemetryLabels,
    TelemetryProjectTitle, TelemetrySequence, TelemetryValueError,
};
pub use text::{
    AprsTextError, AprsTextField, BulletinText, CompressedPositionText, ItemName, MessageAddressee,
    MessageText, MiceStatusText, ObjectName, PositionReportText, StatusText, TimestampedStatusText,
    WeatherComment,
};
pub use units::{
    AprsSymbol, Course, CourseError, Fahrenheit, Heading, MessageId, MessageIdError, MiceSpeed,
    Speed, SpeedError, SymbolError, SymbolOverlay, SymbolTable, SymbolTableError, TemperatureError,
    Tocall,
};
pub use weather::{
    AprsPositionlessWeatherReport, AprsWeather, BarometricPressure, Humidity, Luminosity, Snowfall,
    ThreeDigitWeatherValue, WeatherValueError, WindDirection,
};

pub mod dprs;
pub mod frequency;

mod build;
mod coordinates;
mod digipeater;
mod error;
mod item;
mod message;
mod messenger;
mod mic_e;
mod packet;
mod position;
mod query;
mod reports;
mod smart_beaconing;
mod station_list;
mod status;
mod telemetry;
mod text;
mod units;
mod weather;
