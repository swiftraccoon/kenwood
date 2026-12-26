// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Sound: 16-bit samples, and checked samples from -1 to 1.

use std::fmt;

/// Samples in a [`PcmFrame`]: 20 ms at 8 kHz.
pub const PCM_FRAME_SAMPLES: usize = 160;

/// Steps of a 16-bit sample in one unit.
const STEPS_PER_UNIT: f32 = 32_768.0;

/// A 16-bit sample as a value from -1 to 1: the sample divided by 32768.
///
/// The result is exact, from -1 for [`i16::MIN`] to 32767/32768.
///
/// ```
/// use mbelib_rs::{sample_to_f32, sample_to_i16};
///
/// assert_eq!(sample_to_f32(-16384), -0.5);
/// assert_eq!(sample_to_i16(-0.5), -16384);
/// ```
#[must_use]
pub fn sample_to_f32(sample: i16) -> f32 {
    f32::from(sample) / STEPS_PER_UNIT
}

/// The 16-bit sample for a value from -1 to 1: the value times 32768 without
/// its fraction, within -32767 and 32767.
///
/// Louder values and infinities give the limit on their side, NaN gives 0. A
/// sample that went through [`sample_to_f32`] comes back unchanged, except that
/// [`i16::MIN`] becomes -32767.
#[must_use]
pub const fn sample_to_i16(value: f32) -> i16 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the fraction is dropped on purpose; the range is clamped"
    )]
    let sample = (value * STEPS_PER_UNIT).clamp(-32_767.0, 32_767.0) as i16;
    sample
}

/// Why [`PcmFrame`] refuses samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PcmError {
    /// The number of samples is not that of a frame.
    Length {
        /// The samples of a frame.
        expected: usize,
        /// The samples that were given.
        actual: usize,
    },
    /// A sample is infinite or not a number.
    NonFinite {
        /// Its place, from zero.
        index: usize,
        /// Its value.
        value: f32,
    },
    /// A sample is below -1 or above 1.
    OutOfRange {
        /// Its place, from zero.
        index: usize,
        /// Its value.
        value: f32,
    },
}

impl fmt::Display for PcmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Length { expected, actual } => write!(
                f,
                "PCM frame has {actual} samples; exactly {expected} required"
            ),
            Self::NonFinite { index, value } => {
                write!(f, "PCM sample {index} is nonfinite: {value}")
            }
            Self::OutOfRange { index, value } => {
                write!(f, "PCM sample {index} is {value}; expected -1 through 1")
            }
        }
    }
}

impl std::error::Error for PcmError {}

/// 20 ms of sound: 160 samples from -1 to 1 at 8 kHz.
///
/// Nothing is clipped: a sample outside the range is refused. 16-bit samples
/// always fit.
///
/// ```
/// use mbelib_rs::{PcmError, PcmFrame};
///
/// let recorded = [1.2; 160];
/// assert_eq!(
///     PcmFrame::new(recorded),
///     Err(PcmError::OutOfRange { index: 0, value: 1.2 })
/// );
/// let clipped = recorded.map(|sample: f32| sample.clamp(-1.0, 1.0));
/// assert_eq!(PcmFrame::new(clipped)?.samples(), &[1.0; 160]);
/// assert_eq!(PcmFrame::from([0_i16; 160]).samples(), &[0.0; 160]);
/// # Ok::<(), PcmError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PcmFrame([f32; PCM_FRAME_SAMPLES]);

impl PcmFrame {
    /// Checks every sample.
    ///
    /// # Errors
    ///
    /// Returns [`PcmError::NonFinite`] or [`PcmError::OutOfRange`] for the first
    /// sample that is not from -1 to 1.
    pub fn new(samples: [f32; PCM_FRAME_SAMPLES]) -> Result<Self, PcmError> {
        for (index, &value) in samples.iter().enumerate() {
            if !value.is_finite() {
                return Err(PcmError::NonFinite { index, value });
            }
            if !(-1.0..=1.0).contains(&value) {
                return Err(PcmError::OutOfRange { index, value });
            }
        }
        Ok(Self(samples))
    }

    /// The samples.
    #[must_use]
    pub const fn samples(&self) -> &[f32; PCM_FRAME_SAMPLES] {
        &self.0
    }
}

impl TryFrom<&[f32]> for PcmFrame {
    type Error = PcmError;
    fn try_from(value: &[f32]) -> Result<Self, Self::Error> {
        let frame = value.try_into().map_err(|_| PcmError::Length {
            expected: PCM_FRAME_SAMPLES,
            actual: value.len(),
        })?;
        Self::new(frame)
    }
}

impl From<[i16; PCM_FRAME_SAMPLES]> for PcmFrame {
    fn from(value: [i16; PCM_FRAME_SAMPLES]) -> Self {
        Self(value.map(sample_to_f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sample_has_an_exact_value_and_comes_back() {
        for sample in i16::MIN..=i16::MAX {
            let value = sample_to_f32(sample);
            assert_eq!(
                f64::from(value).to_bits(),
                (f64::from(sample) / 32_768.0).to_bits(),
                "the value of {sample} in unit scale"
            );
            assert_eq!(
                sample_to_i16(value),
                sample.max(-32_767),
                "{sample} comes back"
            );
        }
    }

    /// The conversion never decreases between two steps, so both sides of every
    /// step stand for all values.
    #[test]
    fn a_value_between_two_samples_gives_the_one_nearer_to_zero() {
        for sample in 1..=i16::MAX {
            let step = sample_to_f32(sample);
            assert_eq!(
                sample_to_i16(step.next_down()),
                sample - 1,
                "just below {sample}"
            );
            assert_eq!(
                sample_to_i16(-step.next_down()),
                1 - sample,
                "just above -{sample}"
            );
        }
    }

    #[test]
    fn values_without_a_sample_give_the_limit_or_silence() {
        for value in [1.0, 1.5, f32::MAX, f32::INFINITY] {
            assert_eq!(sample_to_i16(value), 32_767, "{value}");
            assert_eq!(sample_to_i16(-value), -32_767, "-{value}");
        }
        for value in [0.0, f32::MIN_POSITIVE, f32::from_bits(1), f32::NAN] {
            assert_eq!(sample_to_i16(value), 0, "{value}");
            assert_eq!(sample_to_i16(-value), 0, "-{value}");
        }
    }

    #[test]
    fn frames_have_160_samples_from_minus_one_to_one() -> Result<(), PcmError> {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut samples = [0.0; PCM_FRAME_SAMPLES];
            samples[159] = value;
            assert!(
                matches!(
                    PcmFrame::new(samples),
                    Err(PcmError::NonFinite { index: 159, .. })
                ),
                "{value}"
            );
        }
        for value in [-1.0001, 1.0001, f32::MAX] {
            let mut samples = [0.0; PCM_FRAME_SAMPLES];
            samples[0] = value;
            assert_eq!(
                PcmFrame::new(samples),
                Err(PcmError::OutOfRange { index: 0, value }),
                "{value}"
            );
        }
        for actual in [0, 159, 161, 320] {
            let expected = PCM_FRAME_SAMPLES;
            assert_eq!(
                PcmFrame::try_from(vec![0.0; actual].as_slice()),
                Err(PcmError::Length { expected, actual }),
                "{actual} samples"
            );
        }
        let lowest = PcmFrame::new([-1.0; PCM_FRAME_SAMPLES])?;
        assert_eq!(
            PcmFrame::from([i16::MIN; PCM_FRAME_SAMPLES]),
            lowest,
            "the lowest 16-bit sample"
        );
        let highest = PcmFrame::new([1.0; PCM_FRAME_SAMPLES])?;
        assert_eq!(
            highest.samples().map(f32::to_bits),
            [1.0_f32.to_bits(); PCM_FRAME_SAMPLES],
            "samples are kept as they are"
        );
        Ok(())
    }
}
