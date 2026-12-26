// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The amplitude of each harmonic of a frame.

use super::stage::{StageError, StageField};

/// The most harmonics that a frame can have.
pub const MAX_HARMONICS: usize = 56;

/// The amplitude of each harmonic of a frame, on a linear scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpectralAmplitudes {
    /// Linear magnitudes per harmonic. Only `num_harmonics` are valid.
    pub(crate) magnitudes: [f32; MAX_HARMONICS],
    /// Number of harmonics actually computed for this frame.
    pub(crate) num_harmonics: usize,
}

impl SpectralAmplitudes {
    /// Checks amplitudes, of which the first `num_harmonics` are in use.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Count`] for more than 56 harmonics,
    /// [`StageError::Value`] for an amplitude that is negative, infinite or not a
    /// number, [`StageError::Padding`] for one that is not in use and not zero,
    /// and [`StageError::ArithmeticRange`] if the total power is infinite.
    pub fn new(magnitudes: [f32; MAX_HARMONICS], num_harmonics: usize) -> Result<Self, StageError> {
        if num_harmonics > MAX_HARMONICS {
            return Err(StageError::Count {
                field: StageField::Magnitudes,
                actual: num_harmonics,
                maximum: MAX_HARMONICS,
            });
        }
        for (index, &value) in magnitudes.iter().enumerate() {
            if !value.is_finite() || value < 0.0 {
                return Err(StageError::Value {
                    field: StageField::Magnitudes,
                    index,
                    value,
                });
            }
            if index >= num_harmonics && value != 0.0 {
                return Err(StageError::Padding {
                    field: StageField::Magnitudes,
                    index,
                });
            }
        }
        let power: f32 = magnitudes.iter().map(|value| value * value).sum();
        if !power.is_finite() {
            return Err(StageError::ArithmeticRange {
                field: StageField::Magnitudes,
            });
        }
        Ok(Self {
            magnitudes,
            num_harmonics,
        })
    }
    /// The amplitudes; those that are not in use are zero.
    #[must_use]
    pub const fn magnitudes(&self) -> &[f32; MAX_HARMONICS] {
        &self.magnitudes
    }
    /// How many are in use.
    #[must_use]
    pub const fn num_harmonics(self) -> usize {
        self.num_harmonics
    }
}
