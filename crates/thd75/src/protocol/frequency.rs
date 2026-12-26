//! The frequency changes that `FQ` can make.

use crate::types::{Band, CatChannelRecord, Frequency, StepSize};

/// A new frequency for a VFO, made by
/// [`Radio::direct_tune`](crate::radio::Radio::direct_tune).
///
/// The old and the new frequency lie in the same range of this table, and both
/// are multiples of the tuning step:
///
/// | Band | Range (MHz) | Tuning step (kHz) |
/// |---|---|---|
/// | A | 146.6 to 147 | 5 |
/// | A | 222 to 223.92 | 20 |
/// | A | 445 to 447 | 12.5, 25 |
/// | B | 145.1 to 145.5 | 5, 10, 20 |
/// | B | 174 to 216 | 25, 50 |
/// | B | 223 to 223.06 | 20 |
/// | B | 445 to 447 | 5 |
///
/// The upper limit is not part of a range, except 223.06 MHz.
///
/// With other changes the radio can change more than the frequency. A jump from
/// 145.240 to 446.000 MHz on Band B also changed the saved mode at `0x639` of
/// the memory, and the way back did not restore it (firmware `1.03.AZM`, USB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfoFrequencyChange {
    band: Band,
    target: Frequency,
}

impl VfoFrequencyChange {
    /// A change from the settings that `FO` has answered, `None` if the table does
    /// not allow it.
    pub(crate) fn new(band: Band, source: &CatChannelRecord, target: Frequency) -> Option<Self> {
        let origin = source.receive_frequency;
        let step = source.receive_step;
        let interval = Interval::at(band, origin)?;
        (Interval::at(band, target) == Some(interval)
            && interval.supports(step)
            && origin.is_aligned_to(step)
            && target.is_aligned_to(step))
        .then_some(Self { band, target })
    }

    /// The band.
    #[must_use]
    pub const fn band(self) -> Band {
        self.band
    }

    /// The new frequency.
    #[must_use]
    pub const fn target(self) -> Frequency {
        self.target
    }
}

/// A range in the table of [`VfoFrequencyChange`]. Each lies in one section of
/// the automatic repeater offset of the TH-D75A (User Manual, chapter 7, Menu
/// 141).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interval {
    VhfA,
    VhfB,
    HighVhf,
    Vhf220,
    Dv223,
    UhfA,
    UhfB,
}

impl Interval {
    /// The range of a frequency.
    pub(crate) const fn at(band: Band, frequency: Frequency) -> Option<Self> {
        match (band, frequency.as_hz()) {
            (Band::A, 146_600_000..147_000_000) => Some(Self::VhfA),
            (Band::B, 145_100_000..145_500_000) => Some(Self::VhfB),
            (Band::B, 174_000_000..216_000_000) => Some(Self::HighVhf),
            (Band::A, 222_000_000..223_920_000) => Some(Self::Vhf220),
            (Band::B, 223_000_000..=223_060_000) => Some(Self::Dv223),
            (Band::A, 445_000_000..447_000_000) => Some(Self::UhfA),
            (Band::B, 445_000_000..447_000_000) => Some(Self::UhfB),
            _ => None,
        }
    }

    /// Whether the range allows a tuning step.
    pub(crate) const fn supports(self, step: StepSize) -> bool {
        match self {
            Self::VhfA | Self::UhfB => matches!(step, StepSize::Hz5000),
            Self::VhfB => matches!(
                step,
                StepSize::Hz5000 | StepSize::Hz10000 | StepSize::Hz20000
            ),
            Self::HighVhf => matches!(step, StepSize::Hz50000 | StepSize::Hz25000),
            Self::Vhf220 | Self::Dv223 => matches!(step, StepSize::Hz20000),
            Self::UhfA => matches!(step, StepSize::Hz25000 | StepSize::Hz12500),
        }
    }
}
