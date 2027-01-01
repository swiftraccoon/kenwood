//! What is wrong with a line or a field.

use std::fmt;

use crate::raw::MAX_SENTENCE_LENGTH;

/// A line that is no sentence, or a field that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NmeaError {
    /// The line is not printable ASCII from `$` to `*` and two hexadecimal digits.
    #[error("\"{line}\" is not a sentence of printable ASCII from $ to a checksum")]
    Framing {
        /// The line, with quotes, backslashes and unprintable bytes escaped.
        line: String,
    },
    /// The address is neither a talker and a formatter, five characters together,
    /// nor `P` and the code of a manufacturer.
    #[error("{line:?} has no valid address")]
    Address {
        /// The line.
        line: String,
    },
    /// The checksum belongs to another text.
    #[error("{line:?} has the checksum {stated:02X} instead of {computed:02X}")]
    Checksum {
        /// The line.
        line: String,
        /// The checksum in the line.
        stated: u8,
        /// The checksum of its text.
        computed: u8,
    },
    /// The line and its end are longer than [`MAX_SENTENCE_LENGTH`].
    #[error(
        "a sentence of {length} bytes and its line end are longer than \
         {MAX_SENTENCE_LENGTH} bytes"
    )]
    TooLong {
        /// The bytes of the line without its end.
        length: usize,
    },
    /// A sentence of this kind has more fields.
    #[error("{sentence} has {actual} fields, fewer than {minimum}")]
    FieldCount {
        /// The kind of sentence.
        sentence: SentenceKind,
        /// The fields that it has.
        actual: usize,
        /// The fields that it needs.
        minimum: usize,
    },
    /// A field holds something else than it should.
    #[error("{sentence} cannot have the {field} {text:?}")]
    Field {
        /// The kind of sentence.
        sentence: SentenceKind,
        /// The field.
        field: SentenceField,
        /// Its text.
        text: String,
    },
}

/// A kind of sentence whose fields are decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SentenceKind {
    /// A [`Gga`](crate::Gga).
    Gga,
    /// A [`Gsa`](crate::Gsa).
    Gsa,
    /// A [`Gsv`](crate::Gsv).
    Gsv,
    /// An [`Rmc`](crate::Rmc).
    Rmc,
    /// A [`Waypoint`](crate::Waypoint).
    Waypoint,
}

impl fmt::Display for SentenceKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Gga => "a GGA sentence",
            Self::Gsa => "a GSA sentence",
            Self::Gsv => "a GSV sentence",
            Self::Rmc => "an RMC sentence",
            Self::Waypoint => "a waypoint",
        })
    }
}

/// A field of a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SentenceField {
    /// The time of day.
    Time,
    /// The date.
    Date,
    /// The latitude in degrees and minutes.
    Latitude,
    /// `N` or `S`.
    LatitudeHemisphere,
    /// The longitude in degrees and minutes.
    Longitude,
    /// `E` or `W`.
    LongitudeHemisphere,
    /// The kind of fix, a number in GGA and a letter in RMC.
    FixKind,
    /// Who chooses how many dimensions the fix has.
    DimensionChoice,
    /// How many dimensions the fix has.
    FixDimensions,
    /// How many satellites the receiver uses, or has in view in GSV.
    Satellites,
    /// The number of a satellite.
    SatelliteNumber,
    /// How high a satellite stands.
    Elevation,
    /// The direction of a satellite.
    Azimuth,
    /// How strong the signal of a satellite is.
    Snr,
    /// The system that the satellites belong to.
    SystemId,
    /// Which signal of the satellites the sentence is about.
    SignalId,
    /// How many sentences the group has.
    SentenceCount,
    /// Which sentence of the group this is.
    SentenceNumber,
    /// The dilution of precision in all three dimensions.
    Pdop,
    /// The horizontal dilution of precision.
    Hdop,
    /// The vertical dilution of precision.
    Vdop,
    /// The altitude.
    Altitude,
    /// The unit of the altitude.
    AltitudeUnit,
    /// The height of the geoid above the ellipsoid.
    GeoidSeparation,
    /// The unit of that height.
    GeoidUnit,
    /// The age of the differential corrections.
    DifferentialAge,
    /// The station that sends the differential corrections.
    DifferentialStation,
    /// Whether the data is valid.
    Status,
    /// The speed over ground.
    Speed,
    /// The course over ground.
    Course,
    /// The magnetic variation.
    Variation,
    /// `E` or `W`.
    VariationDirection,
    /// Whether the position is safe for navigation.
    NavigationStatus,
    /// The table and the code of an APRS symbol.
    Symbol,
}

impl fmt::Display for SentenceField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Time => "time",
            Self::Date => "date",
            Self::Latitude => "latitude",
            Self::LatitudeHemisphere => "latitude hemisphere",
            Self::Longitude => "longitude",
            Self::LongitudeHemisphere => "longitude hemisphere",
            Self::FixKind => "kind of fix",
            Self::DimensionChoice => "choice of dimensions",
            Self::FixDimensions => "dimensions of the fix",
            Self::Satellites => "satellite count",
            Self::SatelliteNumber => "satellite number",
            Self::Elevation => "elevation",
            Self::Azimuth => "azimuth",
            Self::Snr => "signal strength",
            Self::SystemId => "system ID",
            Self::SignalId => "signal ID",
            Self::SentenceCount => "sentence count",
            Self::SentenceNumber => "sentence number",
            Self::Pdop => "PDOP",
            Self::Hdop => "HDOP",
            Self::Vdop => "VDOP",
            Self::Altitude => "altitude",
            Self::AltitudeUnit => "altitude unit",
            Self::GeoidSeparation => "geoid separation",
            Self::GeoidUnit => "geoid separation unit",
            Self::DifferentialAge => "age of corrections",
            Self::DifferentialStation => "station of corrections",
            Self::Status => "status",
            Self::Speed => "speed",
            Self::Course => "course",
            Self::Variation => "magnetic variation",
            Self::VariationDirection => "magnetic variation direction",
            Self::NavigationStatus => "navigation status",
            Self::Symbol => "symbol",
        })
    }
}
