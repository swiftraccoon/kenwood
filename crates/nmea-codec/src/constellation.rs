//! The systems of navigation satellites.

use std::fmt;

/// A system of navigation satellites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[doc(alias = "GNSS")]
pub enum Constellation {
    /// GPS, and the satellites of SBAS, which send corrections for it.
    Gps,
    /// GLONASS.
    Glonass,
    /// Galileo.
    Galileo,
    /// `BeiDou`.
    BeiDou,
    /// QZSS.
    Qzss,
    /// `NavIC`.
    NavIc,
}

impl Constellation {
    /// The system of a talker. `GN` is a receiver that uses several.
    pub(crate) fn from_talker(talker: &str) -> Option<Self> {
        Some(match talker {
            "GP" => Self::Gps,
            "GL" => Self::Glonass,
            "GA" => Self::Galileo,
            "GB" | "BD" => Self::BeiDou,
            "GQ" | "QZ" => Self::Qzss,
            "GI" => Self::NavIc,
            _ => return None,
        })
    }

    /// The system of the system ID in a GSA sentence.
    pub(crate) const fn from_system_id(id: u8) -> Option<Self> {
        Some(match id {
            1 => Self::Gps,
            2 => Self::Glonass,
            3 => Self::Galileo,
            4 => Self::BeiDou,
            5 => Self::Qzss,
            6 => Self::NavIc,
            _ => return None,
        })
    }
}

/// Writes its name, such as `Galileo`.
impl fmt::Display for Constellation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Gps => "GPS",
            Self::Glonass => "GLONASS",
            Self::Galileo => "Galileo",
            Self::BeiDou => "BeiDou",
            Self::Qzss => "QZSS",
            Self::NavIc => "NavIC",
        })
    }
}
