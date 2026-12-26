//! The numbers that all parts take, checked when they are created.

use std::fmt;

use checked_newtype::{
    checked_integer_traits, checked_value_traits, finite_float_traits, forward_formats,
};

/// Which number is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DspParameter {
    /// A sample rate.
    SampleRate,
    /// A frequency.
    Frequency,
    /// A width or a cutoff frequency.
    Bandwidth,
    /// The level that the gain control aims at.
    Target,
    /// The time in which the gain falls.
    AttackTime,
    /// The time in which the gain rises.
    DecayTime,
    /// The largest gain.
    MaximumGain,
}

impl fmt::Display for DspParameter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::SampleRate => "sample rate in hertz",
            Self::Frequency => "frequency in hertz",
            Self::Bandwidth => "bandwidth in hertz",
            Self::Target => "AGC target amplitude",
            Self::AttackTime => "AGC attack time in milliseconds",
            Self::DecayTime => "AGC decay time in milliseconds",
            Self::MaximumGain => "AGC maximum gain",
        })
    }
}

/// Why a number, or a combination of numbers, was refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DspError {
    /// The number is not finite, or it is not above zero where it must be.
    InvalidParameter {
        /// Which number it is.
        parameter: DspParameter,
        /// Rejected number.
        value: f64,
    },
    /// The number of coefficients is even or below 3.
    InvalidTapCount {
        /// Rejected number.
        count: usize,
    },
    /// The factor between two sample rates is 0.
    InvalidRateFactor,
    /// The size of an FFT is below 2.
    InvalidFftSize {
        /// Rejected size.
        size: usize,
    },
    /// The cutoff frequency is too high for the sample rate.
    InvalidCutoff {
        /// Rejected frequency in hertz.
        cutoff_hz: f64,
        /// The frequency that it must be below, in hertz.
        maximum_hz: f64,
    },
    /// The passband is empty, or reaches half the sample rate on one side.
    InvalidPassband {
        /// Rejected lower edge in hertz.
        low_hz: f64,
        /// Rejected upper edge in hertz.
        high_hz: f64,
        /// Sample rate in hertz.
        sample_rate_hz: f32,
    },
    /// There are no coefficients, or one is not finite.
    InvalidTaps {
        /// Position of the first one that is not finite, or `None` if there are none.
        index: Option<usize>,
    },
    /// A time of the gain control is so long at this sample rate that the gain
    /// would never change.
    InvalidAgcTiming {
        /// Sample rate in hertz.
        sample_rate_hz: f32,
        /// Rejected time in milliseconds.
        milliseconds: f32,
    },
}

impl fmt::Display for DspError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParameter { parameter, value } => {
                write!(formatter, "invalid {parameter}: {value}")
            }
            Self::InvalidTapCount { count } => {
                write!(
                    formatter,
                    "tap count {count} must be odd and at least three"
                )
            }
            Self::InvalidRateFactor => formatter.write_str("rate factor must be positive"),
            Self::InvalidFftSize { size } => {
                write!(formatter, "FFT size {size} must be at least two")
            }
            Self::InvalidCutoff {
                cutoff_hz,
                maximum_hz,
            } => {
                write!(
                    formatter,
                    "cutoff {cutoff_hz} Hz must be below {maximum_hz} Hz"
                )
            }
            Self::InvalidPassband {
                low_hz,
                high_hz,
                sample_rate_hz,
            } => {
                write!(
                    formatter,
                    "invalid band {low_hz}..{high_hz} Hz at {sample_rate_hz} samples/s"
                )
            }
            Self::InvalidTaps { index: Some(index) } => {
                write!(formatter, "coefficient {index} is not finite")
            }
            Self::InvalidTaps { index: None } => formatter.write_str("FIR coefficients are empty"),
            Self::InvalidAgcTiming {
                sample_rate_hz,
                milliseconds,
            } => {
                write!(
                    formatter,
                    "AGC time {milliseconds} ms has no positive tracking coefficient at {sample_rate_hz} samples/s"
                )
            }
        }
    }
}

impl std::error::Error for DspError {}

/// A sample rate in hertz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleRate(f32);

impl SampleRate {
    /// Accept a finite rate above zero.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] for any other number.
    pub const fn new(hz: f32) -> Result<Self, DspError> {
        if hz.is_finite() && hz > 0.0 {
            Ok(Self(hz))
        } else {
            Err(DspError::InvalidParameter {
                parameter: DspParameter::SampleRate,
                value: hz as f64,
            })
        }
    }

    /// Return the rate in hertz.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

checked_value_traits!(SampleRate, f32, get, DspError);
finite_float_traits!(SampleRate, get);
forward_formats!(SampleRate, get: Display);

/// A frequency in hertz. It can be negative: in a complex signal, these are the
/// frequencies below the center.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frequency(f64);

impl Frequency {
    /// Accept a finite frequency.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] for any other number.
    pub const fn new(hz: f64) -> Result<Self, DspError> {
        if hz.is_finite() {
            Ok(Self(if hz == 0.0 { 0.0 } else { hz }))
        } else {
            Err(DspError::InvalidParameter {
                parameter: DspParameter::Frequency,
                value: hz,
            })
        }
    }

    /// Return the frequency in hertz.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

checked_value_traits!(Frequency, f64, get, DspError);
finite_float_traits!(Frequency, get);
forward_formats!(Frequency, get: Display);

/// The width or the cutoff frequency of a filter, in hertz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bandwidth(f32);

impl Bandwidth {
    /// Accept a finite width above zero. Whether it suits a sample rate is checked
    /// when a filter is designed.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] for any other number.
    pub const fn new(hz: f32) -> Result<Self, DspError> {
        if hz.is_finite() && hz > 0.0 {
            Ok(Self(hz))
        } else {
            Err(DspError::InvalidParameter {
                parameter: DspParameter::Bandwidth,
                value: hz as f64,
            })
        }
    }

    /// Return the width in hertz.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

checked_value_traits!(Bandwidth, f32, get, DspError);
finite_float_traits!(Bandwidth, get);
forward_formats!(Bandwidth, get: Display);

/// The number of coefficients of a designed filter. It is odd and at least 3.
///
/// More coefficients make the edges of the filter steeper, but cost more time
/// and delay the signal by about half as many samples. There is no upper limit;
/// a filter that does not fit into the memory panics or aborts the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TapCount(usize);

impl TapCount {
    /// Accept an odd number from 3.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidTapCount`] for any other number.
    pub const fn new(count: usize) -> Result<Self, DspError> {
        if count >= 3 && count % 2 == 1 {
            Ok(Self(count))
        } else {
            Err(DspError::InvalidTapCount { count })
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

checked_integer_traits!(TapCount, usize, get, DspError);
forward_formats!(TapCount, get: Display);

/// The whole number by which a sample rate is divided or multiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RateFactor(usize);

impl RateFactor {
    /// Accept a number from 1.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidRateFactor`] for 0.
    pub const fn new(factor: usize) -> Result<Self, DspError> {
        if factor > 0 {
            Ok(Self(factor))
        } else {
            Err(DspError::InvalidRateFactor)
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

checked_integer_traits!(RateFactor, usize, get, DspError);
forward_formats!(RateFactor, get: Display);

/// The number of samples in one FFT, at least 2.
///
/// Powers of two are usually the fastest. There is no upper limit; a size that
/// does not fit into the memory panics or aborts the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FftSize(usize);

impl FftSize {
    /// Accept a number from 2.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidFftSize`] for 0 and 1.
    pub const fn new(size: usize) -> Result<Self, DspError> {
        if size >= 2 {
            Ok(Self(size))
        } else {
            Err(DspError::InvalidFftSize { size })
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

checked_integer_traits!(FftSize, usize, get, DspError);
forward_formats!(FftSize, get: Display);

pub(crate) fn positive(value: f32, parameter: DspParameter) -> Result<f32, DspError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(DspError::InvalidParameter {
            parameter,
            value: f64::from(value),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_domains_reject_nonfinite_and_nonpositive_values() {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.0, -1.0] {
            assert!(SampleRate::new(value).is_err(), "rate {value}");
            assert!(Bandwidth::new(value).is_err(), "width {value}");
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(Frequency::new(value).is_err(), "frequency {value}");
        }
        for count in [0, 1, 2, 4] {
            assert!(TapCount::new(count).is_err(), "count {count}");
        }
        assert!(RateFactor::new(0).is_err(), "zero factor");
        assert!(FftSize::new(0).is_err(), "zero FFT size");
        assert!(FftSize::new(1).is_err(), "one-sample FFT size");
    }

    #[test]
    fn scalar_conversions_preserve_boundary_values() -> Result<(), Box<dyn std::error::Error>> {
        let tiny = f32::from_bits(1);
        assert_eq!(
            f32::from(SampleRate::try_from(tiny)?).to_bits(),
            tiny.to_bits()
        );
        assert_eq!(
            f32::from(Bandwidth::try_from(f32::MAX)?).to_bits(),
            f32::MAX.to_bits()
        );
        assert_eq!(
            f64::from(Frequency::try_from(-f64::MAX)?).to_bits(),
            (-f64::MAX).to_bits()
        );
        assert_eq!(usize::from(TapCount::try_from(3)?), 3);
        assert_eq!(usize::from(RateFactor::try_from(usize::MAX)?), usize::MAX);
        assert_eq!(usize::from(FftSize::try_from(3)?), 3);
        let mut frequencies = std::collections::HashSet::new();
        let _inserted = frequencies.insert(Frequency::new(-0.0)?);
        assert!(
            frequencies.contains(&Frequency::new(0.0)?),
            "signed zero has one equality/hash identity"
        );
        Ok(())
    }
}
