// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The checked inputs of the encoder's steps.

use std::fmt;

use realfft::num_complex::Complex;

/// Bins of a [`Spectrum`]: 0 Hz to 4 kHz in steps of 31.25 Hz.
pub const SPECTRUM_BINS: usize = 129;
/// Samples of a [`PitchHistory`], about 38 ms.
pub const PITCH_HISTORY_SAMPLES: usize = 301;
/// The pitch periods that the encoder tries: 21 to 122 samples in steps of a
/// half.
pub const PITCH_ERROR_CANDIDATES: usize = 203;

/// What a [`StageError`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageField {
    /// A bin of a [`Spectrum`], or its total power.
    Spectrum,
    /// A sample of a [`PitchHistory`].
    PitchHistory,
    /// A [`FundamentalBin`].
    FundamentalBin,
    /// A pitch period in samples.
    PitchPeriod,
    /// A [`PitchMetric`].
    PitchMetric,
    /// The voicing of the bands.
    Voicing,
    /// The amplitudes of the harmonics.
    Magnitudes,
    /// The amplitudes of the frame before.
    PreviousMagnitudes,
    /// The gain of the frame before.
    PreviousGain,
    /// A bit of [`CodewordBits`].
    CodewordBit,
}

/// Why a step of the encoder refuses its input or has no result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StageError {
    /// A number is outside its range, infinite or not a number.
    Value {
        /// What it belongs to.
        field: StageField,
        /// Its place in the array, from zero; zero for a single value.
        index: usize,
        /// The number.
        value: f32,
    },
    /// More entries are in use than the array has.
    Count {
        /// What the array holds.
        field: StageField,
        /// The entries in use.
        actual: usize,
        /// The entries that the array has.
        maximum: usize,
    },
    /// An entry that is not in use is not zero.
    Padding {
        /// What the array holds.
        field: StageField,
        /// The place of the first such entry, from zero.
        index: usize,
    },
    /// Valid inputs led to a number that is too large for an `f32`.
    ArithmeticRange {
        /// What the number belongs to.
        field: StageField,
    },
    /// A bit is neither 0 nor 1.
    Bit {
        /// The place of the first such bit, from zero.
        index: usize,
        /// Its value.
        value: u8,
    },
    /// The number of bands does not fit the number of harmonics.
    BandCount {
        /// The harmonics.
        harmonics: usize,
        /// The bands that they need.
        expected: usize,
        /// The bands that were given.
        actual: usize,
    },
}

impl fmt::Display for StageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Value {
                field,
                index,
                value,
            } => write!(formatter, "invalid {field:?} value {value} at {index}"),
            Self::Count {
                field,
                actual,
                maximum,
            } => write!(formatter, "{field:?} count {actual} exceeds {maximum}"),
            Self::Padding { field, index } => {
                write!(formatter, "{field:?} padding is nonzero at {index}")
            }
            Self::ArithmeticRange { field } => {
                write!(formatter, "{field:?} arithmetic exceeds finite f32 range")
            }
            Self::Bit { index, value } => write!(
                formatter,
                "codeword bit {index} is {value}; expected zero or one"
            ),
            Self::BandCount {
                harmonics,
                expected,
                actual,
            } => write!(
                formatter,
                "{harmonics} harmonics require {expected} bands; received {actual}"
            ),
        }
    }
}

impl std::error::Error for StageError {}

/// The spectrum of a frame; every bin and the total power are finite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spectrum(pub(crate) [Complex<f32>; SPECTRUM_BINS]);

impl Spectrum {
    /// The spectrum of silence.
    pub const ZERO: Self = Self([Complex::new(0.0, 0.0); SPECTRUM_BINS]);

    /// Checks every bin and the total power.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for a bin that is infinite or not a number,
    /// and [`StageError::ArithmeticRange`] if the total power is infinite.
    pub fn new(bins: [Complex<f32>; SPECTRUM_BINS]) -> Result<Self, StageError> {
        for (index, bin) in bins.iter().enumerate() {
            for value in [bin.re, bin.im] {
                if !value.is_finite() {
                    return Err(StageError::Value {
                        field: StageField::Spectrum,
                        index,
                        value,
                    });
                }
            }
        }
        let power: f32 = bins.iter().map(Complex::norm_sqr).sum();
        if !power.is_finite() {
            return Err(StageError::ArithmeticRange {
                field: StageField::Spectrum,
            });
        }
        Ok(Self(bins))
    }

    /// The bins, from 0 Hz to 4 kHz.
    #[must_use]
    pub const fn bins(&self) -> &[Complex<f32>; SPECTRUM_BINS] {
        &self.0
    }
}

/// The filtered sound in which the encoder looks for the pitch; every sample is
/// finite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PitchHistory<'a>(pub(crate) &'a [f32; PITCH_HISTORY_SAMPLES]);

impl<'a> PitchHistory<'a> {
    /// Checks every sample.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for the first sample that is infinite or not
    /// a number.
    pub fn new(samples: &'a [f32; PITCH_HISTORY_SAMPLES]) -> Result<Self, StageError> {
        for (index, &value) in samples.iter().enumerate() {
            if !value.is_finite() {
                return Err(StageError::Value {
                    field: StageField::PitchHistory,
                    index,
                    value,
                });
            }
        }
        Ok(Self(samples))
    }
    /// The samples, oldest first.
    #[must_use]
    pub const fn samples(self) -> &'a [f32; PITCH_HISTORY_SAMPLES] {
        self.0
    }
}

/// A pitch in bins of a [`Spectrum`]: above 0 and up to 128 (4 kHz).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FundamentalBin(f32);

impl FundamentalBin {
    /// Checks a pitch; for a period of `n` samples it is `256 / n`.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for a value that is not above 0 and at most
    /// 128.
    pub const fn new(value: f32) -> Result<Self, StageError> {
        if !value.is_finite() || value <= 0.0 || value > 128.0 {
            Err(StageError::Value {
                field: StageField::FundamentalBin,
                index: 0,
                value,
            })
        } else {
            Ok(Self(value))
        }
    }
    /// The pitch in bins.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// How well a pitch fits, from 0 to 1. As a confidence 1 is best; as an error,
/// which is `1 - confidence`, 0 is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PitchMetric(f32);

impl PitchMetric {
    /// Checks a value.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for a value that is not from 0 to 1.
    pub const fn new(value: f32) -> Result<Self, StageError> {
        if !value.is_finite() || value < 0.0 || value > 1.0 {
            Err(StageError::Value {
                field: StageField::PitchMetric,
                index: 0,
                value,
            })
        } else {
            Ok(Self(value))
        }
    }
    /// The value.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// The error of every pitch period that the encoder tries, from 0 (the sound
/// repeats after this period) to 1. Made by [`compute_e_p`].
///
/// [`compute_e_p`]: crate::stages::compute_e_p
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PitchErrors(pub(crate) [f32; PITCH_ERROR_CANDIDATES]);

impl PitchErrors {
    /// Checks every error.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for the first one that is not from 0 to 1.
    pub fn new(values: [f32; PITCH_ERROR_CANDIDATES]) -> Result<Self, StageError> {
        for (index, &value) in values.iter().enumerate() {
            if PitchMetric::new(value).is_err() {
                return Err(StageError::Value {
                    field: StageField::PitchMetric,
                    index,
                    value,
                });
            }
        }
        Ok(Self(values))
    }
    /// The errors; entry `n` belongs to a period of `21 + n / 2` samples.
    #[must_use]
    pub const fn scores(&self) -> &[f32; PITCH_ERROR_CANDIDATES] {
        &self.0
    }
}

/// The 72 bits of a frame with its error correction, one byte (0 or 1) each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodewordBits([u8; 72]);

impl CodewordBits {
    /// Checks that every byte is 0 or 1.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Bit`] for the first one that is not.
    pub fn new(values: [u8; 72]) -> Result<Self, StageError> {
        for (index, &value) in values.iter().enumerate() {
            if value > 1 {
                return Err(StageError::Bit { index, value });
            }
        }
        Ok(Self(values))
    }
    /// The bits: C0 at 0 to 23, C1 at 24 to 46, C2 at 47 to 57, C3 at 58 to 71.
    #[must_use]
    pub const fn bits(&self) -> &[u8; 72] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PcmFrame;
    use crate::stages::{
        EncoderBuffers, FftPlan, PitchEstimate, PitchTracker, PrevFrameState, SpectralAmplitudes,
        VuvDecisions, VuvState, analyze_frame, compute_e_p, detect_vuv_and_sa, quantize,
    };
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn values_outside_their_range_are_refused() -> TestResult {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(PitchMetric::new(value).is_err());
            assert!(FundamentalBin::new(value).is_err());
            let mut bins = [Complex::new(0.0, 0.0); SPECTRUM_BINS];
            bins[128].im = value;
            assert!(matches!(
                Spectrum::new(bins),
                Err(StageError::Value { index: 128, .. })
            ));
            let mut history = [0.0; PITCH_HISTORY_SAMPLES];
            history[300] = value;
            assert!(matches!(
                PitchHistory::new(&history),
                Err(StageError::Value { index: 300, .. })
            ));
            let mut errors = [0.5; PITCH_ERROR_CANDIDATES];
            errors[202] = value;
            assert!(matches!(
                PitchErrors::new(errors),
                Err(StageError::Value { index: 202, .. })
            ));
        }
        for value in [-0.1, 1.1] {
            assert!(PitchMetric::new(value).is_err());
        }
        for value in [0.0, -1.0, 128.01] {
            assert!(FundamentalBin::new(value).is_err());
        }
        let _dc_edge = FundamentalBin::new(f32::MIN_POSITIVE)?;
        let _nyquist = FundamentalBin::new(128.0)?;
        let confidence = PitchMetric::new(1.0)?;
        assert!(PitchEstimate::new(1.99, confidence).is_err());
        let estimate = PitchEstimate::new(20.0, confidence)?;
        assert_eq!(estimate.f0_hz().to_bits(), 400.0_f32.to_bits());
        assert!(matches!(
            Spectrum::new([Complex::new(f32::MAX, 0.0); SPECTRUM_BINS]),
            Err(StageError::ArithmeticRange { .. })
        ));
        let mut codeword = [0; 72];
        codeword[71] = 2;
        assert!(matches!(
            CodewordBits::new(codeword),
            Err(StageError::Bit {
                index: 71,
                value: 2
            })
        ));
        Ok(())
    }

    #[test]
    fn counts_and_unused_entries_are_checked() -> TestResult {
        assert!(matches!(
            VuvDecisions::new([false; 12], 13),
            Err(StageError::Count { .. })
        ));
        assert!(matches!(
            VuvDecisions::new([true; 12], 11),
            Err(StageError::Padding { index: 11, .. })
        ));
        assert!(matches!(
            SpectralAmplitudes::new([0.0; 56], 57),
            Err(StageError::Count { .. })
        ));
        assert!(matches!(
            SpectralAmplitudes::new([1.0; 56], 55),
            Err(StageError::Padding { index: 55, .. })
        ));
        assert!(matches!(
            SpectralAmplitudes::new([f32::MAX; 56], 56),
            Err(StageError::ArithmeticRange { .. })
        ));
        assert!(matches!(
            SpectralAmplitudes::new([-1.0; 56], 56),
            Err(StageError::Value { .. })
        ));
        assert!(matches!(
            PrevFrameState::new([0.0; 57], 57, 0.0),
            Err(StageError::Count { .. })
        ));
        assert!(matches!(
            PrevFrameState::new([f32::NAN; 57], 1, 0.0),
            Err(StageError::Value { .. })
        ));
        assert!(matches!(
            PrevFrameState::new([0.0; 57], 1, f32::INFINITY),
            Err(StageError::Value { .. })
        ));
        let pitch = PitchEstimate::new(80.0, PitchMetric::new(0.5)?)?;
        let bands = VuvDecisions::new([false; 12], 1)?;
        let amplitudes = SpectralAmplitudes::new([0.0; 56], 6)?;
        assert!(matches!(
            quantize(pitch, bands, &amplitudes, &PrevFrameState::ZERO),
            Err(StageError::BandCount {
                expected: 2,
                actual: 1,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn the_stages_fit_together_and_an_error_changes_nothing() -> TestResult {
        let mut buffers = EncoderBuffers::new();
        let mut plan = FftPlan::new();
        let spectrum = analyze_frame(&PcmFrame::new([0.0; 160])?, &mut buffers, &mut plan);
        assert_eq!(spectrum, Spectrum::ZERO);
        let mut tracker = PitchTracker::new();
        let pitch = tracker.estimate(buffers.pitch_est_buf())?;
        let errors = compute_e_p(buffers.pitch_est_buf())?;
        let _future_pitch = tracker.estimate_with_lookahead(&errors, &errors, &errors);
        let fundamental = FundamentalBin::new(256.0 / pitch.period_samples())?;
        let (voicing, amplitudes) = detect_vuv_and_sa(
            &spectrum,
            fundamental,
            &mut VuvState::new(),
            PitchMetric::new(1.0 - pitch.confidence())?,
        )?;
        let quantized = quantize(pitch, voicing, &amplitudes, &PrevFrameState::ZERO)?;
        assert!(quantized.data_bits().iter().all(|&bit| bit <= 1));
        assert!(quantized.previous_state().harmonics() <= 56);
        let mut unchanged = tracker;
        let excessive = [f32::MAX; PITCH_HISTORY_SAMPLES];
        assert!(matches!(
            tracker.estimate(PitchHistory::new(&excessive)?),
            Err(StageError::ArithmeticRange { .. })
        ));
        let after = tracker.estimate(buffers.pitch_est_buf())?;
        let expected = unchanged.estimate(buffers.pitch_est_buf())?;
        assert_eq!(after, expected);
        Ok(())
    }
}
