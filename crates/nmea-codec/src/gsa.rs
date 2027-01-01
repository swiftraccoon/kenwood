//! GSA: the satellites in use, and how well they stand.

use std::fmt;

use crate::constellation::Constellation;
use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::fields::{Fields, hexadecimal_digit, integer, unsigned};
use crate::raw::RawSentence;

/// A GSA sentence: the satellites that the receiver uses, and how well they
/// stand.
///
/// A receiver that uses several satellite systems sends one for each. A
/// sentence has room for twelve satellites, so it can name fewer than the
/// receiver uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Gsa {
    raw: RawSentence,
    choice: Option<DimensionChoice>,
    dimensions: FixDimensions,
    satellites: Vec<u16>,
    pdop: Option<f64>,
    hdop: Option<f64>,
    vdop: Option<f64>,
    constellation: Option<Constellation>,
}

/// No number of a sentence is NaN, so each sentence equals itself.
impl Eq for Gsa {}

impl Gsa {
    pub(crate) fn decode(raw: RawSentence) -> Result<Self, NmeaError> {
        let fields = Fields::new(SentenceKind::Gsa, raw.fields(), 17)?;
        let choice = fields.optional(0, SentenceField::DimensionChoice, |text| match text {
            "A" => Some(DimensionChoice::Automatic),
            "M" => Some(DimensionChoice::Manual),
            _ => None,
        })?;
        let dimensions = fields.optional(1, SentenceField::FixDimensions, |text| match text {
            "1" => Some(FixDimensions::NoFix),
            "2" => Some(FixDimensions::Two),
            "3" => Some(FixDimensions::Three),
            _ => None,
        })?;
        let mut satellites: Vec<u16> = Vec::new();
        for index in 2..14 {
            let number = fields.optional(index, SentenceField::SatelliteNumber, integer::<u16>)?;
            satellites.extend(number);
        }
        let system_id = fields.optional(17, SentenceField::SystemId, hexadecimal_digit)?;
        Ok(Self {
            choice,
            dimensions: dimensions.unwrap_or(FixDimensions::NoFix),
            satellites,
            pdop: fields.optional(14, SentenceField::Pdop, unsigned)?,
            hdop: fields.optional(15, SentenceField::Hdop, unsigned)?,
            vdop: fields.optional(16, SentenceField::Vdop, unsigned)?,
            constellation: system_id
                .and_then(Constellation::from_system_id)
                .or_else(|| raw.talker().and_then(Constellation::from_talker)),
            raw,
        })
    }

    /// The sentence as it came.
    #[must_use]
    pub const fn raw(&self) -> &RawSentence {
        &self.raw
    }

    /// Who chooses between a fix in two and one in three dimensions.
    #[must_use]
    pub const fn choice(&self) -> Option<DimensionChoice> {
        self.choice
    }

    /// Whether the fix has an altitude.
    #[must_use]
    pub const fn dimensions(&self) -> FixDimensions {
        self.dimensions
    }

    /// The numbers of the satellites that the receiver uses.
    ///
    /// [`SatelliteInView::number`](crate::SatelliteInView::number) counts them
    /// in the same way.
    #[must_use]
    pub const fn satellites(&self) -> &[u16] {
        self.satellites.as_slice()
    }

    /// The dilution of precision in all three dimensions: the lower, the better
    /// the satellites stand.
    #[must_use]
    pub const fn pdop(&self) -> Option<f64> {
        self.pdop
    }

    /// The dilution of precision of the latitude and longitude.
    #[must_use]
    pub const fn hdop(&self) -> Option<f64> {
        self.hdop
    }

    /// The dilution of precision of the altitude.
    #[must_use]
    pub const fn vdop(&self) -> Option<f64> {
        self.vdop
    }

    /// The system that the satellites belong to.
    ///
    /// The sentence names it at its end, in NMEA 0183 from version 4.1, or by
    /// its talker. `None` for the talker `GN` alone, which stands for several
    /// systems.
    #[must_use]
    pub const fn constellation(&self) -> Option<Constellation> {
        self.constellation
    }
}

/// Who chooses between a fix in two and one in three dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DimensionChoice {
    /// `A`: the receiver.
    Automatic,
    /// `M`: the user.
    Manual,
}

/// How many dimensions a fix has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FixDimensions {
    /// `1`, or an empty field: there is no fix.
    NoFix,
    /// `2`: latitude and longitude.
    #[doc(alias = "2D")]
    Two,
    /// `3`: latitude, longitude and altitude.
    #[doc(alias = "3D")]
    Three,
}

/// Writes `no fix`, `2D` or `3D`.
impl fmt::Display for FixDimensions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoFix => "no fix",
            Self::Two => "2D",
            Self::Three => "3D",
        })
    }
}
