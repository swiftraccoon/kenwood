//! A decoded sentence of any kind.

use std::fmt;

use crate::error::NmeaError;
use crate::gga::Gga;
use crate::gsa::Gsa;
use crate::gsv::Gsv;
use crate::raw::{RawSentence, printable};
use crate::rmc::Rmc;
use crate::waypoint::Waypoint;

/// A decoded sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sentence {
    /// The position, how good it is, and the altitude.
    Gga(Gga),
    /// The satellites that the receiver uses, and how well they stand.
    Gsa(Gsa),
    /// The satellites that the receiver has in view.
    Gsv(Gsv),
    /// The position, the speed, the course and the date.
    Rmc(Rmc),
    /// The position of another station or of an object.
    Waypoint(Waypoint),
    /// Any other sentence.
    Other(RawSentence),
}

impl Sentence {
    /// Read one line without its line end.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RawSentence::parse`], [`NmeaError::FieldCount`] when
    /// a field is missing, and [`NmeaError::Field`] when one cannot be read.
    pub fn parse(line: impl AsRef<[u8]>) -> Result<Self, NmeaError> {
        let line = printable(line.as_ref())?;
        if Waypoint::is_one(line) {
            return Waypoint::parse(line).map(Self::Waypoint);
        }
        let raw = RawSentence::parse(line)?;
        match (raw.talker(), raw.formatter()) {
            (Some(_), "GGA") => Gga::decode(raw).map(Self::Gga),
            (Some(_), "GSA") => Gsa::decode(raw).map(Self::Gsa),
            (Some(_), "GSV") => Gsv::decode(raw).map(Self::Gsv),
            (Some(_), "RMC") => Rmc::decode(raw).map(Self::Rmc),
            _ => Ok(Self::Other(raw)),
        }
    }

    /// The sentence as it came, from `$` to its checksum.
    ///
    /// A program that takes sentences wants a carriage return and a line feed
    /// behind it.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match self {
            Self::Gga(gga) => gga.raw().as_str(),
            Self::Gsa(gsa) => gsa.raw().as_str(),
            Self::Gsv(gsv) => gsv.raw().as_str(),
            Self::Rmc(rmc) => rmc.raw().as_str(),
            Self::Waypoint(waypoint) => waypoint.as_str(),
            Self::Other(raw) => raw.as_str(),
        }
    }
}

/// Decode the fields of a sentence whose frame is right.
///
/// # Errors
///
/// Returns the errors of [`Sentence::parse`] for fields.
impl TryFrom<RawSentence> for Sentence {
    type Error = NmeaError;

    fn try_from(raw: RawSentence) -> Result<Self, Self::Error> {
        Self::parse(raw.as_str())
    }
}

/// Writes [`Sentence::as_str`].
impl fmt::Display for Sentence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
