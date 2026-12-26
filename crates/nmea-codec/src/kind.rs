//! How a receiver found a position.

use std::fmt;

/// How a receiver found a position: a digit in a GGA sentence, a letter in an
/// RMC sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FixKind {
    /// `0` or `N`: it has found none.
    NoFix,
    /// `1` or `A`: by satellites alone.
    Autonomous,
    /// `2` or `D`: with differential corrections.
    Differential,
    /// `3` or `P`: with the precise positioning service.
    Precise,
    /// `4` or `R`: with real-time kinematic corrections, fixed.
    RtkFixed,
    /// `5` or `F`: with real-time kinematic corrections, floating.
    RtkFloat,
    /// `6` or `E`: by dead reckoning.
    Estimated,
    /// `7` or `M`: entered by hand.
    Manual,
    /// `8` or `S`: simulated.
    Simulated,
    /// Any other digit or letter.
    Other(char),
}

impl FixKind {
    /// The digit of a GGA sentence.
    pub(crate) const fn from_digit(digit: char) -> Option<Self> {
        Some(match digit {
            '0' => Self::NoFix,
            '1' => Self::Autonomous,
            '2' => Self::Differential,
            '3' => Self::Precise,
            '4' => Self::RtkFixed,
            '5' => Self::RtkFloat,
            '6' => Self::Estimated,
            '7' => Self::Manual,
            '8' => Self::Simulated,
            '9' => Self::Other(digit),
            _ => return None,
        })
    }

    /// The letter of an RMC sentence.
    pub(crate) const fn from_letter(letter: char) -> Option<Self> {
        Some(match letter {
            'N' => Self::NoFix,
            'A' => Self::Autonomous,
            'D' => Self::Differential,
            'P' => Self::Precise,
            'R' => Self::RtkFixed,
            'F' => Self::RtkFloat,
            'E' => Self::Estimated,
            'M' => Self::Manual,
            'S' => Self::Simulated,
            _ if letter.is_ascii_uppercase() => Self::Other(letter),
            _ => return None,
        })
    }

    /// The digit that a GGA sentence has for it, 0 to 9. A letter without a meaning
    /// has none.
    #[must_use]
    pub const fn digit(self) -> Option<u8> {
        Some(match self {
            Self::NoFix => 0,
            Self::Autonomous => 1,
            Self::Differential => 2,
            Self::Precise => 3,
            Self::RtkFixed => 4,
            Self::RtkFloat => 5,
            Self::Estimated => 6,
            Self::Manual => 7,
            Self::Simulated => 8,
            Self::Other('9') => 9,
            Self::Other(_) => return None,
        })
    }

    /// Whether the receiver has measured the position with satellites.
    #[must_use]
    pub const fn is_measured(self) -> bool {
        matches!(
            self,
            Self::Autonomous | Self::Differential | Self::Precise | Self::RtkFixed | Self::RtkFloat
        )
    }
}

/// Writes it in words, such as `autonomous`.
impl fmt::Display for FixKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoFix => "no fix",
            Self::Autonomous => "autonomous",
            Self::Differential => "differential",
            Self::Precise => "precise",
            Self::RtkFixed => "RTK fixed",
            Self::RtkFloat => "RTK float",
            Self::Estimated => "estimated",
            Self::Manual => "manual",
            Self::Simulated => "simulated",
            Self::Other(code) => return write!(formatter, "unknown ({code})"),
        })
    }
}
