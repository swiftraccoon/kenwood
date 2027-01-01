//! What a station announces, and its text.

use std::fmt;

use super::{CtcssTone, DStarRepeater, DcsCode, NominalRange, RepeaterOffset, VoiceFrequency};

/// The frequency on which a station can be called, and how to set a radio to
/// it.
///
/// `None` in a field means that the text does not say it. [`Self::from_text`]
/// reads the text, [`Display`](fmt::Display) writes it.
///
/// A program that receives packets asks [`AprsData::frequency`] for it.
///
/// [`AprsData::frequency`]: crate::AprsData::frequency
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias("QSY", "TUNE", "AFRS"))]
pub struct FrequencyInfo {
    /// Where the station transmits, so that others listen there.
    pub frequency: VoiceFrequency,
    /// Where the station listens, if its text names a frequency for that.
    pub receive: Option<VoiceFrequency>,
    /// FM with its tone and width, or D-STAR.
    pub mode: Option<VoiceMode>,
    /// Where the station listens, as a distance from [`Self::frequency`].
    /// Without it, a radio takes the offset that is usual in its region.
    pub shift: Option<RepeaterShift>,
    /// How far the station reaches.
    pub range: Option<NominalRange>,
}

impl FrequencyInfo {
    /// Announce a frequency and nothing else.
    #[must_use]
    pub const fn new(frequency: VoiceFrequency) -> Self {
        Self {
            frequency,
            receive: None,
            mode: None,
            shift: None,
            range: None,
        }
    }
}

/// Writes the text that announces the frequency. Radios look for it at the
/// start of a status or comment, so other text goes behind it, after a space.
///
/// Give a [`RepeaterShift`] its offset when other text follows: a sign alone in
/// front of it is read as a dash.
///
/// ```
/// use aprs::StatusText;
/// use aprs::frequency::{FrequencyInfo, RepeaterShift, VoiceFrequency};
///
/// let info = FrequencyInfo {
///     shift: Some(RepeaterShift::Simplex),
///     ..FrequencyInfo::new(VoiceFrequency::from_kilohertz(146_520)?)
/// };
/// let status = StatusText::new(&format!("{info} Monitoring"))?;
/// assert_eq!(status.as_str(), "146.520MHz -000 Monitoring");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
impl fmt::Display for FrequencyInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.frequency)?;
        if let Some(receive) = self.receive {
            write!(formatter, " {}rx", receive.digits())?;
        }
        // A tone stands in front of the shift, D-STAR behind it.
        let (fm, dstar) = match self.mode {
            Some(mode @ VoiceMode::Fm { .. }) => (Some(mode), None),
            mode => (None, mode),
        };
        if let Some(fm) = fm {
            write!(formatter, " {fm}")?;
        }
        if let Some(shift) = self.shift {
            write!(formatter, " {shift}")?;
        }
        if let Some(dstar) = dstar {
            write!(formatter, " {dstar}")?;
        }
        if let Some(range) = self.range {
            write!(formatter, " {range}")?;
        }
        Ok(())
    }
}

/// How a station talks on its frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceMode {
    /// FM.
    Fm {
        /// The tone or code that a caller needs.
        tone: FmTone,
        /// The deviation.
        width: FmWidth,
    },
    /// D-STAR, over the repeater if there is one.
    DStar(Option<DStarRepeater>),
}

/// Writes four characters for FM, `T107` for example, and `D-STAR` or
/// `D-STAR>W1AW   B` for D-STAR.
impl fmt::Display for VoiceMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (tone, width) = match self {
            Self::Fm { tone, width } => (*tone, *width),
            Self::DStar(None) => return formatter.pad("D-STAR"),
            Self::DStar(Some(repeater)) => return formatter.pad(&format!("D-STAR>{repeater}")),
        };
        // The case of the first letter is the width.
        let (wide, narrow, rest) = match tone {
            FmTone::Off => return formatter.pad(width.choose("Toff", "tOFF")),
            FmTone::Burst => return formatter.pad(width.choose("1750", "l750")),
            FmTone::Tone(tone) => ('T', 't', tone.decihertz() / 10),
            FmTone::Ctcss(tone) => ('C', 'c', tone.decihertz() / 10),
            FmTone::Dcs(code) => ('D', 'd', code.code()),
        };
        formatter.pad(&format!("{}{rest:03}", width.choose(wide, narrow)))
    }
}

/// The tone or code that a caller needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FmTone {
    /// `Toff`: none.
    Off,
    /// `T107`: this CTCSS tone, to be sent only.
    Tone(CtcssTone),
    /// `C107`: this CTCSS tone, to be sent and listened for.
    Ctcss(CtcssTone),
    /// `D023`: this DCS code, to be sent and listened for.
    Dcs(DcsCode),
    /// `1750`: a burst of 1750 Hz, to be sent first.
    Burst,
}

/// The deviation of an FM station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias("NFM", "FM Narrow"))]
pub enum FmWidth {
    /// Wide, the usual one. The tone begins with a capital letter: `T107`.
    Wide,
    /// Narrow. The tone begins with a small letter: `t107`, `l750`.
    Narrow,
}

impl FmWidth {
    const fn choose<T: Copy>(self, wide: T, narrow: T) -> T {
        match self {
            Self::Wide => wide,
            Self::Narrow => narrow,
        }
    }
}

/// Where a station listens, seen from where it transmits.
///
/// A sign alone stands for the offset that is usual there. The user manual of
/// the TH-D75 has this form, the specification does not. In front of free text
/// it is read as a dash: `146.940MHz - Net` has no shift, `146.940MHz -` and
/// `146.940MHz - R25m Net` have one. What a radio reads there was not tried.
///
/// ```
/// use aprs::frequency::{FrequencyInfo, RepeaterOffset, RepeaterShift, VoiceFrequency};
///
/// let usual = FrequencyInfo {
///     shift: Some(RepeaterShift::Minus(None)),
///     ..FrequencyInfo::new(VoiceFrequency::from_kilohertz(146_940)?)
/// };
/// assert_eq!(FrequencyInfo::from_text("146.940MHz -"), Some(usual));
/// let read = FrequencyInfo::from_text("146.940MHz - Net").ok_or("a frequency")?;
/// assert_eq!(read.shift, None);
///
/// // With an offset, it is a shift in front of any text.
/// let shift = RepeaterShift::Minus(Some(RepeaterOffset::from_kilohertz(600)?));
/// let read = FrequencyInfo::from_text("146.940MHz -060 Net").ok_or("a frequency")?;
/// assert_eq!(read.shift, Some(shift));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterShift {
    /// `-000`: on the same frequency.
    Simplex,
    /// `+500`: so far above it. Without an offset, `+` alone.
    Plus(Option<RepeaterOffset>),
    /// `-060`: so far below it. Without an offset, `-` alone.
    Minus(Option<RepeaterOffset>),
}

/// Writes the sign, and the offset as three digits in steps of 10 kHz.
impl fmt::Display for RepeaterShift {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (sign, offset) = match self {
            Self::Simplex => return formatter.pad("-000"),
            Self::Plus(offset) => ("+", offset),
            Self::Minus(offset) => ("-", offset),
        };
        match offset {
            Some(offset) => formatter.pad(&format!("{sign}{:03}", offset.kilohertz() / 10)),
            None => formatter.pad(sign),
        }
    }
}
