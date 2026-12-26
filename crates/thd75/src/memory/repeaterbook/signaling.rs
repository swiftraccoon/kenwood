//! Tones between the list and a channel.

use super::{BookError, RepeaterRow, StoredChannel};
use crate::types::{CrossToneType, CtcssCode, DcsCode, ToneCode, ToneMode};
use std::fmt;

/// A tone column of the list, or the tone that a channel sends or waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessTone {
    /// The column is empty: the list does not say whether there is a tone.
    Unknown,
    /// `CSQ`: no tone.
    Csq,
    /// A CTCSS tone such as `100.0`, or the tone burst `1750`, which only the radio
    /// sends.
    Analog(ToneCode),
    /// A DCS code such as `D023`.
    Dcs(DcsCode),
}

impl fmt::Display for AccessTone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => formatter.write_str("unknown"),
            Self::Csq => formatter.write_str("CSQ"),
            Self::Analog(code) => {
                let decihertz = code.as_decihertz();
                write!(formatter, "{}.{}", decihertz / 10, decihertz % 10)
            }
            Self::Dcs(code) => code.fmt(formatter),
        }
    }
}

impl AccessTone {
    /// Reads an empty text, `CSQ`, a tone in hertz such as `100.0` or a DCS code
    /// such as `D023`. `None` means that it is none of these or not in the tables
    /// of the radio.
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
            return DcsCode::from_code(digits.parse().ok()?).map(Self::Dcs);
        }
        ToneCode::from_decihertz(decihertz(text)?).map(Self::Analog)
    }

    /// The tones that a channel sends and waits for, in this order. Tones that are
    /// stored but not switched on do not count.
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

    /// Whether the list says something else than `current`.
    pub(super) fn differs(self, current: Self) -> bool {
        self != Self::Unknown && self != current
    }

    /// The tone, or `fallback` if the list does not say one.
    fn specified_or(self, fallback: Self) -> Self {
        if self == Self::Unknown {
            fallback
        } else {
            self
        }
    }
}

/// Reads a decimal number of hertz as tenths of a hertz. The digits after the
/// first decimal place must be zeros.
fn decihertz(text: &str) -> Option<u16> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number(whole) || !is_number(fraction) {
        return None;
    }
    let tenths = match fraction.trim_end_matches('0') {
        "" => 0,
        digit if digit.len() == 1 => digit.parse().ok()?,
        _ => return None,
    };
    whole
        .parse::<u16>()
        .ok()?
        .checked_mul(10)?
        .checked_add(tenths)
}

/// How a channel stores two tones, or `None` if it cannot: a tone only on
/// receive, two different DCS codes, or 1750 Hz on receive.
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
    /// Sets the tones of a channel. Those that the list does not say stay as they
    /// are.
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
