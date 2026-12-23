//! RMC: the fix, the speed, the course and the date.

use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::fields::{Fields, character, unsigned};
use crate::kind::FixKind;
use crate::position::Position;
use crate::raw::RawSentence;
use crate::time::{UtcDate, UtcTime};

/// An RMC sentence: the position, the speed, the course and the date.
///
/// A receiver leaves out what it does not know.
#[derive(Debug, Clone, PartialEq)]
pub struct Rmc {
    raw: RawSentence,
    time: Option<UtcTime>,
    status: RmcStatus,
    position: Option<Position>,
    speed_knots: Option<f64>,
    course_degrees: Option<f64>,
    date: Option<UtcDate>,
    variation_degrees: Option<f64>,
    kind: Option<FixKind>,
    navigation_status: Option<NavigationStatus>,
}

/// No number of a sentence is NaN, so each sentence equals itself.
impl Eq for Rmc {}

impl Rmc {
    pub(crate) fn decode(raw: RawSentence) -> Result<Self, NmeaError> {
        let fields = Fields::new(SentenceKind::Rmc, raw.fields(), 11)?;
        let status = match fields.text(1) {
            "A" => RmcStatus::Active,
            "V" => RmcStatus::Void,
            _ => return Err(fields.error(1, SentenceField::Status)),
        };
        let (speed, course) = fields.speed_and_course(6)?;
        let variation = fields.optional(9, SentenceField::Variation, |text| {
            unsigned(text).filter(|degrees| *degrees <= 180.0)
        })?;
        let variation = match (variation, fields.text(10)) {
            (None, "" | "E" | "W") => None,
            (Some(degrees), "E") => Some(degrees),
            (Some(degrees), "W") => Some(-degrees),
            _ => return Err(fields.error(10, SentenceField::VariationDirection)),
        };
        let kind = fields.optional(11, SentenceField::FixKind, |text| {
            character(text).and_then(FixKind::from_letter)
        })?;
        let navigation_status = fields.optional(12, SentenceField::NavigationStatus, |text| {
            character(text).and_then(NavigationStatus::from_letter)
        })?;
        Ok(Self {
            time: fields.time(0)?,
            status,
            position: fields.position(2)?,
            speed_knots: speed,
            course_degrees: course,
            date: fields.date(8)?,
            variation_degrees: variation,
            kind,
            navigation_status,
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

    /// Whether the data is valid.
    #[must_use]
    pub const fn status(&self) -> RmcStatus {
        self.status
    }

    /// The position.
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        self.position
    }

    /// The speed over ground.
    #[must_use]
    pub const fn speed_knots(&self) -> Option<f64> {
        self.speed_knots
    }

    /// The course over ground, clockwise from true north, less than 360. A receiver
    /// that stands still may have none.
    #[must_use]
    pub const fn course_degrees(&self) -> Option<f64> {
        self.course_degrees
    }

    /// The date of the fix.
    #[must_use]
    pub const fn date(&self) -> Option<UtcDate> {
        self.date
    }

    /// The magnetic variation, west negative.
    #[must_use]
    pub const fn variation_degrees(&self) -> Option<f64> {
        self.variation_degrees
    }

    /// How the receiver found the position. NMEA 0183 has it from version 2.3.
    #[must_use]
    pub const fn kind(&self) -> Option<FixKind> {
        self.kind
    }

    /// Whether the position is safe for navigation. NMEA 0183 has it from version
    /// 4.1.
    #[must_use]
    pub const fn navigation_status(&self) -> Option<NavigationStatus> {
        self.navigation_status
    }

    /// Whether the sentence has a time and a valid position measured with
    /// satellites.
    #[must_use]
    pub const fn has_fix(&self) -> bool {
        let is_measured = match self.kind {
            Some(kind) => kind.is_measured(),
            None => true,
        };
        matches!(self.status, RmcStatus::Active)
            && is_measured
            && !matches!(self.navigation_status, Some(NavigationStatus::Unsafe))
            && self.time.is_some()
            && self.position.is_some()
    }
}

/// Whether the data of an RMC sentence is valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RmcStatus {
    /// `A`: it is.
    Active,
    /// `V`: it is not.
    Void,
}

/// Whether a position is safe for navigation.
///
/// Many receivers do not tell. Those of u-blox send `V` with every position, by
/// their [interface description, section
/// 2.7.17](https://content.u-blox.com/sites/default/files/documents/u-blox-F10-SPG-6.00_InterfaceDescription_UBX-23002975.pdf).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NavigationStatus {
    /// `S`: it is.
    Safe,
    /// `C`: with caution.
    Caution,
    /// `U`: it is not.
    Unsafe,
    /// `V`: the receiver does not provide it.
    NotProvided,
    /// Any other letter.
    Other(char),
}

impl NavigationStatus {
    const fn from_letter(letter: char) -> Option<Self> {
        Some(match letter {
            'S' => Self::Safe,
            'C' => Self::Caution,
            'U' => Self::Unsafe,
            'V' => Self::NotProvided,
            _ if letter.is_ascii_uppercase() => Self::Other(letter),
            _ => return None,
        })
    }
}
