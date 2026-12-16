//! Conversion between active channel signaling and the two CSV tone columns.

use super::{BookError, RepeaterRow, StoredChannel};
use crate::types::{CrossToneType, CtcssCode, DcsCode, ToneCode, ToneMode};
use std::fmt;

/// One direction of repeater access signaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessTone {
    /// Empty field, with no assertion about signaling.
    Unknown,
    /// Explicit carrier squelch, with no active tone.
    Csq,
    /// A CTCSS frequency or the 1750 Hz transmit tone burst.
    Analog(ToneCode),
    /// A digital coded squelch code.
    Dcs(DcsCode),
}

impl fmt::Display for AccessTone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => formatter.write_str("unknown"),
            Self::Csq => formatter.write_str("CSQ"),
            Self::Analog(code) => write!(formatter, "{:.1}", code.as_hz()),
            Self::Dcs(code) => code.fmt(formatter),
        }
    }
}

impl AccessTone {
    /// Parse a blank, `CSQ`, a decimal tone frequency in Hz or a
    /// three-digit DCS value such as `D023`. Returns `None` for invalid
    /// syntax or values outside the radio's tone tables.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Some(Self::Unknown);
        }
        if text.eq_ignore_ascii_case("CSQ") {
            return Some(Self::Csq);
        }
        if let Some(digits) = text.strip_prefix(['D', 'd']) {
            if digits.len() != 3 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let value = digits.parse::<u16>().ok()?;
            return (0..DcsCode::COUNT)
                .filter_map(|index| DcsCode::new(index).ok())
                .find(|code| code.code_value() == value)
                .map(Self::Dcs);
        }
        let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
        if whole.is_empty()
            || fraction.is_empty()
            || fraction.trim_end_matches('0').len() > 1
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        // Both operands are decimal literals with at most one significant
        // fractional digit. Reject any extra precision before conversion.
        let hz = text.parse::<f64>().ok()?;
        (0..=ToneCode::MAX_INDEX)
            .filter_map(|index| ToneCode::new(index).ok())
            .find(|code| code.as_hz().to_bits() == hz.to_bits())
            .map(Self::Analog)
    }

    /// Active uplink and downlink signaling, in that order. Inactive
    /// indices in the record do not contribute to either value.
    #[must_use]
    pub fn effective(record: &StoredChannel) -> (Self, Self) {
        let tone = Self::Analog(record.tone_code);
        let ctcss = Self::Analog(record.ctcss_code.into());
        let dcs = Self::Dcs(record.dcs_code);
        match record.tone_mode {
            ToneMode::Off => (Self::Csq, Self::Csq),
            ToneMode::Tone => (tone, Self::Csq),
            ToneMode::Ctcss => (ctcss, ctcss),
            ToneMode::Dcs => (dcs, dcs),
            ToneMode::CrossTone => match record.cross_tone.tone_type() {
                CrossToneType::DcsOff => (dcs, Self::Csq),
                CrossToneType::ToneDcs => (tone, dcs),
                CrossToneType::DcsCtcss => (dcs, ctcss),
                CrossToneType::ToneCtcss => (tone, ctcss),
            },
        }
    }

    pub(super) fn differs(self, current: Self) -> bool {
        self != Self::Unknown && self != current
    }

    fn specified_or(self, fallback: Self) -> Self {
        if self == Self::Unknown {
            fallback
        } else {
            self
        }
    }
}

pub(super) fn encoding(
    uplink: AccessTone,
    downlink: AccessTone,
) -> Option<(ToneMode, Option<CrossToneType>)> {
    use AccessTone::{Analog, Csq, Dcs};
    if let Analog(rx) = downlink {
        let _decoder = CtcssCode::try_from(rx).ok()?;
    }
    let cross = match (uplink.specified_or(Csq), downlink.specified_or(Csq)) {
        (Csq, Csq) => return Some((ToneMode::Off, None)),
        (Analog(_), Csq) => return Some((ToneMode::Tone, None)),
        (Analog(tx), Analog(rx)) if tx == rx => return Some((ToneMode::Ctcss, None)),
        (Dcs(tx), Dcs(rx)) if tx == rx => return Some((ToneMode::Dcs, None)),
        (Dcs(_), Csq) => CrossToneType::DcsOff,
        (Analog(_), Dcs(_)) => CrossToneType::ToneDcs,
        (Dcs(_), Analog(_)) => CrossToneType::DcsCtcss,
        (Analog(_), Analog(_)) => CrossToneType::ToneCtcss,
        _ => return None,
    };
    Some((ToneMode::CrossTone, Some(cross)))
}

impl RepeaterRow {
    pub(super) fn set_tones(&self, record: &mut StoredChannel) -> Result<(), BookError> {
        use AccessTone::{Analog, Dcs};
        let (tx, rx) = AccessTone::effective(record);
        let uplink = self.uplink.specified_or(tx);
        let downlink = self.downlink.specified_or(rx);
        let (mode, cross) = encoding(uplink, downlink)
            .ok_or_else(|| self.unsupported("the signaling pair cannot be stored together"))?;
        if let Analog(code) = uplink {
            record.tone_code = code;
        }
        if let Analog(code) = downlink {
            record.ctcss_code = CtcssCode::try_from(code)?;
        }
        if let (Dcs(code), _) | (_, Dcs(code)) = (uplink, downlink) {
            record.dcs_code = code;
        }
        if let Some(cross) = cross {
            record.cross_tone = cross.into();
        }
        record.tone_mode = mode;
        Ok(())
    }
}
