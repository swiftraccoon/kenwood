//! The repeaters of a D-STAR channel.

use std::fmt;

use super::{StoredCallsign, StoredChannel};
use crate::error::ValidationError;
use crate::memory::repeater_list::RepeaterListKind;
use crate::types::ToneCode;

#[cfg(test)]
#[path = "repeater_tests.rs"]
mod tests;

/// The route of a D-STAR transmission: what happens to it after the repeater
/// (RPT1) has received it.
///
/// The radio has the four of them in the menu `ROUTE` of its DR mode. There the
/// route decides what RPT2 is; [`dr`](crate::memory::dr) says how. In a stored
/// channel and in DV mode RPT2 stays as it is stored, whatever the route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterRoute {
    /// The repeater sends it out itself (`Repeater Communication`, 0). RPT2 is
    /// RPT1.
    Repeater,
    /// Another repeater of the same zone sends it out (`Intra-zone
    /// Communication`, 1). RPT2 is that repeater.
    IntraZone,
    /// The gateway of the repeater takes it to a reflector or to a repeater
    /// elsewhere (`Inter-zone Communication`, 2). RPT2 is the gateway.
    InterZone,
    /// RPT2 was entered by the operator (`Direct Input(RPT2)`, 3). A channel that
    /// the command `ME` stores has this route, with `DIRECT` as RPT1 and RPT2.
    DirectInput,
}

impl RepeaterRoute {
    /// All four, in the order of their numbers.
    pub const ALL: [Self; 4] = [
        Self::Repeater,
        Self::IntraZone,
        Self::InterZone,
        Self::DirectInput,
    ];

    /// The route with the number in the two low bits of `bits`.
    pub(super) const fn from_low_bits(bits: u8) -> Self {
        match bits & 0x03 {
            0 => Self::Repeater,
            1 => Self::IntraZone,
            2 => Self::InterZone,
            _ => Self::DirectInput,
        }
    }

    /// The stored number, 0 to 3.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Repeater => 0,
            Self::IntraZone => 1,
            Self::InterZone => 2,
            Self::DirectInput => 3,
        }
    }
}

impl fmt::Display for RepeaterRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Repeater => "repeater",
            Self::IntraZone => "intra-zone",
            Self::InterZone => "inter-zone",
            Self::DirectInput => "direct input",
        })
    }
}

/// The repeaters that a D-STAR channel uses.
///
/// ```
/// use kenwood_tmd750::types::{ChannelRepeater, StoredCallsign};
///
/// // The repeater W1AW on module B, linked to a reflector.
/// let repeater = ChannelRepeater::Gateway {
///     repeater: StoredCallsign::new("W1AW   B")?,
///     gateway: StoredCallsign::new("W1AW   G")?,
/// };
/// # let _ = repeater;
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// The eighth character of such a callsign is the module of the repeater, and
/// `G` for a gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelRepeater {
    /// No repeater. RPT1 and RPT2 are [`StoredCallsign::DIRECT`].
    #[doc(alias = "Simplex Call")]
    Direct,
    /// This repeater, which sends out itself what it receives. It is RPT1 and
    /// RPT2.
    Repeater(StoredCallsign),
    /// A repeater, and another one of its zone that sends out what the first
    /// receives.
    IntraZone {
        /// The repeater that receives (RPT1).
        repeater: StoredCallsign,
        /// The repeater that sends (RPT2).
        other: StoredCallsign,
    },
    /// A repeater and its gateway, for a reflector or a repeater elsewhere.
    Gateway {
        /// The repeater (RPT1).
        repeater: StoredCallsign,
        /// Its gateway (RPT2).
        gateway: StoredCallsign,
    },
}

impl ChannelRepeater {
    /// RPT1, RPT2 and the route.
    const fn parts(self) -> (StoredCallsign, StoredCallsign, RepeaterRoute) {
        match self {
            Self::Direct => (
                StoredCallsign::DIRECT,
                StoredCallsign::DIRECT,
                RepeaterRoute::DirectInput,
            ),
            Self::Repeater(repeater) => (repeater, repeater, RepeaterRoute::Repeater),
            Self::IntraZone { repeater, other } => (repeater, other, RepeaterRoute::IntraZone),
            Self::Gateway { repeater, gateway } => (repeater, gateway, RepeaterRoute::InterZone),
        }
    }
}

impl StoredChannel {
    /// Use these repeaters: set [`Self::rpt1`], [`Self::rpt2`] and
    /// [`Self::route`].
    pub const fn set_repeater(&mut self, repeater: ChannelRepeater) {
        (self.rpt1, self.rpt2, self.route) = repeater.parts();
    }
}

/// What a stored channel has in the place of the tone that it sends.
///
/// When the radio stores a channel from DR mode, it stores there which list the
/// repeater was taken from. Such a channel keeps its own copy of the repeater's
/// frequency and callsigns, so it does not need the list any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredTone {
    /// The tone.
    Tone(ToneCode),
    /// The list with the repeater: `0xF5` for the repeater list, `0xF0` for the
    /// hotspot list.
    List(RepeaterListKind),
}

impl StoredTone {
    /// The byte for the repeater list.
    const REPEATER_LIST: u8 = 0xF5;
    /// The byte for the hotspot list.
    const HOTSPOT_LIST: u8 = 0xF0;

    /// What the stored byte says.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] for a number that is neither
    /// a list nor a tone.
    pub(super) fn from_byte(byte: u8) -> Result<Self, ValidationError> {
        match byte {
            Self::REPEATER_LIST => Ok(Self::List(RepeaterListKind::Repeater)),
            Self::HOTSPOT_LIST => Ok(Self::List(RepeaterListKind::Hotspot)),
            _ => ToneCode::new(byte).map(Self::Tone),
        }
    }

    /// The stored byte.
    pub(super) const fn to_byte(self) -> u8 {
        match self {
            Self::Tone(tone) => tone.as_raw(),
            Self::List(RepeaterListKind::Repeater) => Self::REPEATER_LIST,
            Self::List(RepeaterListKind::Hotspot) => Self::HOTSPOT_LIST,
        }
    }

    /// The tone as the commands `FO` and `ME` report it: number 24, 151.4 Hz, in
    /// the place of a list.
    #[must_use]
    pub fn reported(self) -> ToneCode {
        match self {
            Self::Tone(tone) => tone,
            Self::List(_) => {
                ToneCode::new(24).unwrap_or_else(|_| unreachable!("there are 50 tones"))
            }
        }
    }

    /// The list with the repeater, if there is one in the place of the tone.
    #[must_use]
    pub const fn list(self) -> Option<RepeaterListKind> {
        match self {
            Self::Tone(_) => None,
            Self::List(kind) => Some(kind),
        }
    }
}

impl From<ToneCode> for StoredTone {
    fn from(tone: ToneCode) -> Self {
        Self::Tone(tone)
    }
}

impl fmt::Display for StoredTone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tone(tone) => tone.fmt(formatter),
            Self::List(kind) => write!(formatter, "{kind} list"),
        }
    }
}
