// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The network of both waveform enhancers.
//!
//! It reads a clip as spectra of 256 samples that begin 64 samples apart, and
//! predicts a complex factor near one for every bin. The corrected spectra,
//! transformed back, overlap and add up to the enhanced clip.
//!
//! All layers work on columns, the values that belong to one spectrum. A column
//! is a list of channels with one value for each bin.
//!
//! ```text
//! samples - spectrum - inp - freq1 - freq2 - down - recurrence - up - mix - out - mask - samples
//!               |                      |                               |           |
//!               |                      +-------------------------------+           |
//!               +------------------------------------------------------------------+
//! ```
//!
//! [`Analysis`] goes from the samples to the recurrence, [`Synthesis`] from
//! there to the samples. What stands between them is the difference between the
//! two models: each enhancer runs its own [`Gru`] layers. The names of the
//! layers are those of the `model.layout.txt` beside each model file.
//!
//! `freq1`, `freq2` and `out` see the columns before and after the one they
//! compute, so a column leaves the network when the third one behind it, or the
//! end of the clip, is known.

use realfft::num_complex::Complex;

pub(crate) use analysis::{Analysis, AnalysisState};
pub(crate) use layers::{Gru, Weights};
pub(crate) use synthesis::{Synthesis, SynthesisState};

mod analysis;
mod layers;
#[cfg(test)]
pub(crate) mod reference;
mod synthesis;

/// Samples of one spectrum: 32 ms at 8 kHz.
const WINDOW: usize = 256;
/// Samples from the start of one spectrum to the next: 8 ms.
const HOP: usize = 64;
/// Bins of a spectrum, from 0 Hz to 4 kHz.
pub(crate) const BINS: usize = WINDOW / 2 + 1;
/// Samples that are mirrored at both ends of a clip. With them, the first
/// sample is the middle of the first spectrum.
const PAD: usize = WINDOW / 2;

/// Samples of the shortest clip that is enhanced: 64 ms. A shorter one comes
/// back unchanged.
pub(crate) const SHORTEST_CLIP: usize = 512;

/// Channels of the layers that keep all bins.
pub(crate) const CHANNELS: usize = 56;
/// Channels at the recurrence.
const REDUCED_CHANNELS: usize = 16;
/// Bins at the recurrence.
const REDUCED_BINS: usize = 32;
/// Values of a column that the recurrence reads.
const RECURRENCE_IN: usize = REDUCED_CHANNELS * REDUCED_BINS;
/// Values of a column that the recurrence writes.
pub(crate) const RECURRENCE_OUT: usize = 256;

/// A column for the recurrence, or from it: the output of `down` or `up`.
pub(crate) type Reduced = [[f32; REDUCED_BINS]; REDUCED_CHANNELS];

/// What a column carries past the recurrence.
#[derive(Clone, Copy)]
pub(crate) struct Column<'a> {
    /// Spectrum of the decoded samples.
    pub(crate) spectrum: &'a [Complex<f32>; BINS],
    /// Output of `freq2`, with [`CHANNELS`] channels.
    pub(crate) trunk: &'a [[f32; BINS]],
}

/// Three columns that follow each other, each with [`CHANNELS`] channels. The
/// next layer computes its output for the middle one.
struct Neighbours {
    columns: [Vec<[f32; BINS]>; 3],
    /// Which of the columns the clip has.
    present: [bool; 3],
}

impl Neighbours {
    /// The columns around the one before the first.
    fn new() -> Self {
        Self {
            columns: std::array::from_fn(|_| vec![[0.0; BINS]; CHANNELS]),
            present: [false; 3],
        }
    }

    /// Moves on by one column and gives the place for the new one, unless the
    /// clip has none.
    fn advance(&mut self, present: bool) -> Option<&mut [[f32; BINS]]> {
        self.columns.rotate_left(1);
        let [_, before, middle] = self.present;
        self.present = [before, middle, present];
        let [_, _, newest] = &mut self.columns;
        present.then_some(newest.as_mut_slice())
    }

    /// All three columns, `None` for those that the clip does not have.
    fn columns(&self) -> [Option<&[[f32; BINS]]>; 3] {
        let [before, middle, after] = &self.columns;
        let [has_before, has_middle, has_after] = self.present;
        [
            has_before.then_some(before.as_slice()),
            has_middle.then_some(middle.as_slice()),
            has_after.then_some(after.as_slice()),
        ]
    }

    /// The middle column.
    fn middle(&self) -> Option<&[[f32; BINS]]> {
        let [_, middle, _] = self.columns();
        middle
    }
}

/// Hann window for the samples of a spectrum, in both directions.
fn window() -> [f32; WINDOW] {
    std::array::from_fn(|n| {
        #[expect(clippy::cast_precision_loss, reason = "both are at most 256")]
        let phase = std::f32::consts::TAU * n as f32 / WINDOW as f32;
        0.5_f32.mul_add(-phase.cos(), 0.5)
    })
}
