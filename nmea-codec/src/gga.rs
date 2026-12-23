//! GGA: the fix, how good it is, and the altitude.

use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::fields::{Fields, character, decimal, integer, unsigned};
use crate::kind::FixKind;
use crate::position::Position;
use crate::raw::RawSentence;
use crate::time::UtcTime;

/// A GGA sentence: the position, how good it is, and the altitude.
///
/// A receiver leaves out what it does not know.
#[derive(Debug, Clone, PartialEq)]
pub struct Gga {
    raw: RawSentence,
    time: Option<UtcTime>,
    position: Option<Position>,
    kind: FixKind,
    satellites: Option<u8>,
    hdop: Option<f64>,
    altitude_meters: Option<f64>,
    geoid_separation_meters: Option<f64>,
    differential_age_seconds: Option<f64>,
    differential_station: Option<u16>,
}

/// No number of a sentence is NaN, so each sentence equals itself.
impl Eq for Gga {}

impl Gga {
    pub(crate) fn decode(raw: RawSentence) -> Result<Self, NmeaError> {
        let fields = Fields::new(SentenceKind::Gga, raw.fields(), 14)?;
        let kind = fields.optional(5, SentenceField::FixKind, |text| {
            character(text).and_then(FixKind::from_digit)
        })?;
        let altitude = fields.meters(8, SentenceField::Altitude, SentenceField::AltitudeUnit)?;
        let geoid_separation =
            fields.meters(10, SentenceField::GeoidSeparation, SentenceField::GeoidUnit)?;
        Ok(Self {
            time: fields.time(0)?,
            position: fields.position(1)?,
            kind: kind.unwrap_or(FixKind::NoFix),
            satellites: fields.optional(6, SentenceField::Satellites, integer)?,
            hdop: fields.optional(7, SentenceField::Hdop, unsigned)?,
            altitude_meters: altitude,
            geoid_separation_meters: geoid_separation,
            differential_age_seconds: fields.optional(
                12,
                SentenceField::DifferentialAge,
                decimal,
            )?,
            differential_station: fields.optional(
                13,
                SentenceField::DifferentialStation,
                integer,
            )?,
            raw,
        })
    }

    /// The sentence as it came.
    #[must_use]
    pub const fn raw(&self) -> &RawSentence {
        &self.raw
    }

    /// The time of the fix.
    #[must_use]
    pub const fn time(&self) -> Option<UtcTime> {
        self.time
    }

    /// The position.
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        self.position
    }

    /// How the receiver found the position.
    #[must_use]
    pub const fn kind(&self) -> FixKind {
        self.kind
    }

    /// How many satellites the receiver uses.
    #[must_use]
    pub const fn satellites(&self) -> Option<u8> {
        self.satellites
    }

    /// The horizontal dilution of precision: the lower, the better the satellites
    /// stand.
    #[must_use]
    pub const fn hdop(&self) -> Option<f64> {
        self.hdop
    }

    /// The altitude of the antenna above mean sea level.
    #[must_use]
    pub const fn altitude_meters(&self) -> Option<f64> {
        self.altitude_meters
    }

    /// The height of mean sea level above the WGS 84 ellipsoid.
    #[must_use]
    pub const fn geoid_separation_meters(&self) -> Option<f64> {
        self.geoid_separation_meters
    }

    /// The age of the differential corrections.
    #[must_use]
    pub const fn differential_age_seconds(&self) -> Option<f64> {
        self.differential_age_seconds
    }

    /// The number of the station that sends the differential corrections.
    #[must_use]
    pub const fn differential_station(&self) -> Option<u16> {
        self.differential_station
    }

    /// Whether the sentence has a time and a position measured with satellites.
    #[must_use]
    pub const fn has_fix(&self) -> bool {
        self.kind.is_measured() && self.time.is_some() && self.position.is_some()
    }
}
