//! Allowed single-interval VFO frequency writes.

use crate::types::{Band, CatChannelRecord, Frequency, StepSize};

/// A short `FQ` write checked against the source VFO's interval and receive grid.
///
/// The driver constructs this from the current `FO` record. Both frequencies
/// must use one supported interval on the same band. On K01 `1.03.AZM` over
/// USB, jumping from 145.240 to 446.000 MHz on Band B changed the saved mode
/// at image offset `0x639` even after returning to 145.240 MHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfoFrequencyChange {
    band: Band,
    target: Frequency,
}

impl VfoFrequencyChange {
    /// Construct only after checking the live source record.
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

    /// Band selected for this change.
    #[must_use]
    pub const fn band(self) -> Band {
        self.band
    }

    /// Receive frequency requested by this change.
    #[must_use]
    pub const fn target(self) -> Frequency {
        self.target
    }
}

// Keep both frequencies inside one TH-D75A automatic repeater offset
// interval (User Manual, chapter 7, Menu 141).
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
