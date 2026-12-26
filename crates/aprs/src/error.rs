//! The errors of this crate.

use thiserror::Error;

/// The part of a received packet that [`AprsError::InvalidTextByte`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AprsWireTextField {
    /// The nine characters of the addressee of a message.
    MessageAddressee,
    /// The nine characters of the name of an object.
    ObjectName,
    /// The time of an object.
    ObjectTimestamp,
    /// A query behind its `?`.
    QueryBody,
    /// The time of a position report.
    PositionTimestamp,
    /// The time of a weather report without a position.
    WeatherTimestamp,
    /// A Maidenhead locator.
    MaidenheadGrid,
    /// A line of a GPS receiver, from its `$` on.
    RawGps,
    /// What a station can do.
    StationCapabilities,
}

impl std::fmt::Display for AprsWireTextField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::MessageAddressee => "APRS message addressee",
            Self::ObjectName => "APRS object name",
            Self::ObjectTimestamp => "APRS object timestamp",
            Self::QueryBody => "APRS query body",
            Self::PositionTimestamp => "APRS position timestamp",
            Self::WeatherTimestamp => "APRS weather timestamp",
            Self::MaidenheadGrid => "APRS Maidenhead grid",
            Self::RawGps => "APRS raw GPS text",
            Self::StationCapabilities => "APRS station capabilities",
        })
    }
}

/// What is wrong with a packet or a value, or why the
/// [messenger](crate::AprsMessenger) cannot do something.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum AprsError {
    /// The information does not have the form of its type, or its type is
    /// unknown.
    #[error("invalid APRS format")]
    InvalidFormat,
    /// A latitude or longitude cannot be read, or is not on the earth.
    #[error("invalid APRS coordinates")]
    InvalidCoordinates,
    /// A Mic-E report has its latitude in the destination of the packet. Read it
    /// with
    /// [`AprsData::from_bytes_with_destination`](crate::AprsData::from_bytes_with_destination).
    #[error("Mic-E data requires destination address; use AprsData::from_bytes_with_destination")]
    MicERequiresDestination,
    /// A Mic-E report cannot have this longitude: rounded to a hundredth of a
    /// minute, it is 180 degrees.
    #[error("Mic-E longitude must round below 180 degrees at hundredth-minute precision")]
    UnrepresentableMiceLongitude,
    /// As many messages wait for their acknowledgement as the configuration
    /// allows.
    #[error("APRS pending message capacity {capacity} is full")]
    PendingMessageCapacity {
        /// How many messages can wait.
        capacity: std::num::NonZeroU16,
    },
    /// An interval of the messenger is zero.
    #[error("APRS messenger intervals must be nonzero")]
    InvalidMessengerInterval,
    /// No message with this ID waits for its acknowledgement.
    #[error("APRS message is no longer pending")]
    UnknownPendingMessage,
    /// The message was sent less than a retry interval ago.
    #[error("APRS message is not eligible for another transmission yet")]
    MessageRetryNotDue,
    /// The message was sent as often as the configuration allows.
    #[error("APRS message transmission attempts are exhausted")]
    MessageAttemptsExhausted,

    /// A part of a received packet that is no
    /// [free text](crate::AprsData#free-text) has a byte that is not ASCII.
    #[error("{field} contains non-ASCII byte {byte:#04X} at byte index {index}")]
    InvalidTextByte {
        /// The part of the packet.
        field: AprsWireTextField,
        /// Where the byte is in this part, counted from 0.
        index: usize,
        /// The byte.
        byte: u8,
    },

    /// A speed is out of range.
    #[error("invalid speed: {0}")]
    InvalidSpeed(#[source] crate::SpeedError),

    /// The parameters of `SmartBeaconing` do not fit together.
    #[error("invalid SmartBeaconing configuration: {0}")]
    InvalidSmartBeaconingConfig(#[source] crate::SmartBeaconingConfigError),

    /// A course or heading is not 0 to 360 degrees.
    #[error("invalid course: {0}")]
    InvalidCourse(#[source] crate::CourseError),

    /// A message ID is not one to five letters and digits.
    #[error("invalid message ID: {0}")]
    InvalidMessageId(#[source] crate::MessageIdError),

    /// A temperature is not -99 to 999 degrees Fahrenheit.
    #[error("invalid temperature: {0}")]
    InvalidTemperature(#[source] crate::TemperatureError),

    /// The table of a symbol is not `/`, `\`, a digit or an uppercase letter.
    #[error("invalid symbol table: {0}")]
    InvalidSymbolTable(#[source] crate::SymbolTableError),

    /// The code of a symbol is not printable ASCII.
    #[error("invalid APRS symbol: {0}")]
    InvalidSymbol(#[source] crate::SymbolError),

    /// The name of a program is not a callsign.
    #[error("invalid tocall: {0}")]
    InvalidTocall(#[source] ax25_codec::Ax25Error),

    /// A digipeater alias is not one to five letters and digits.
    #[error("invalid digipeater alias: {0}")]
    InvalidDigipeaterAlias(#[source] crate::DigipeaterAliasError),

    /// The name of an object is not a text it can have.
    #[error("invalid APRS object name: {0}")]
    InvalidObjectName(#[source] crate::AprsTextError),

    /// The packet inside of a third-party packet cannot be read.
    #[error("invalid third-party packet: {0}")]
    InvalidThirdPartyPacket(#[from] ax25_codec::PacketTextError),

    /// A time cannot be read, or does not exist.
    #[error("invalid APRS timestamp: {0}")]
    InvalidTimestamp(#[source] crate::TimestampError),
}
