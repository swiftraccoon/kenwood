// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! From the recurrence to the samples.

use std::collections::VecDeque;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner};

use super::layers::{Conv, ConvShape, Dense, Weights, activate};
use super::{
    BINS, CHANNELS, Column, HOP, Neighbours, PAD, RECURRENCE_IN, RECURRENCE_OUT, REDUCED_BINS,
    REDUCED_CHANNELS, Reduced, WINDOW, window,
};

const MIX: ConvShape = ConvShape {
    inputs: CHANNELS + REDUCED_CHANNELS,
    outputs: CHANNELS,
    groups: 1,
    bins: 1,
    columns: 1,
    stride: 1,
    padding: 0,
};

/// Its two output channels are the real and the imaginary part of the mask.
const OUT: ConvShape = ConvShape {
    inputs: CHANNELS,
    outputs: 2,
    groups: 1,
    bins: 3,
    columns: 3,
    stride: 1,
    padding: 1,
};

/// Factor that undoes the gain of the transform to a spectrum and back.
#[expect(clippy::cast_precision_loss, reason = "256 is exact")]
const TRANSFORM_GAIN: f32 = 1.0 / WINDOW as f32;

/// The layers behind the recurrence and the transform back to samples.
pub(crate) struct Synthesis {
    up: Dense,
    mix: Conv,
    out: Conv,
    transform: Arc<dyn ComplexToReal<f32>>,
    window: [f32; WINDOW],
}

/// What [`Synthesis`] keeps of the clip it writes.
pub(crate) struct SynthesisState {
    /// Output of `up`.
    up: Reduced,
    /// Input of `mix`: the trunk, and behind it the output of `up` in all bins.
    joined: Vec<[f32; BINS]>,
    /// Output of `mix`.
    mix: Neighbours,
    /// The newest spectrum, behind the one before it.
    spectra: [[Complex<f32>; BINS]; 2],
    /// Output of `out`.
    mask: [[f32; BINS]; 2],
    masked: [Complex<f32>; BINS],
    windowed: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    /// Sums of the windows that overlap so far, and of their squared weights,
    /// from `position` on.
    overlap: VecDeque<(f32, f32)>,
    /// Samples written, with the mirrored ones in front of the clip.
    position: usize,
}

impl Synthesis {
    /// Weights that the layers read.
    pub(crate) const WEIGHTS: usize =
        Dense::weights(RECURRENCE_OUT, RECURRENCE_IN) + MIX.weights() + OUT.weights();

    pub(crate) fn read(weights: &mut Weights<'_>) -> Self {
        Self {
            up: Dense::read(weights, RECURRENCE_OUT, RECURRENCE_IN),
            mix: Conv::read(weights, MIX),
            out: Conv::read(weights, OUT),
            transform: RealFftPlanner::new().plan_fft_inverse(WINDOW),
            window: window(),
        }
    }

    /// The state before the first column of a clip.
    pub(crate) fn start(&self) -> SynthesisState {
        SynthesisState {
            up: [[0.0; REDUCED_BINS]; REDUCED_CHANNELS],
            joined: vec![[0.0; BINS]; CHANNELS + REDUCED_CHANNELS],
            mix: Neighbours::new(),
            spectra: [[Complex::ZERO; BINS]; 2],
            mask: [[0.0; BINS]; 2],
            masked: [Complex::ZERO; BINS],
            windowed: self.transform.make_output_vec(),
            scratch: self.transform.make_scratch_vec(),
            overlap: VecDeque::with_capacity(WINDOW),
            position: 0,
        }
    }

    /// Reads a column and the output of the recurrence for it, and adds the
    /// samples that are complete to `samples`.
    pub(crate) fn push(
        &self,
        state: &mut SynthesisState,
        column: Column<'_>,
        recurrence: &[f32],
        samples: &mut Vec<f32>,
    ) {
        self.up.run(recurrence, state.up.as_flattened_mut());
        let (trunk, upsampled) = state.joined.split_at_mut(CHANNELS);
        trunk.copy_from_slice(column.trunk);
        for (values, reduced) in upsampled.iter_mut().zip(&state.up) {
            for (bin, value) in values.iter_mut().enumerate() {
                let nearest = reduced.get(bin * REDUCED_BINS / BINS);
                *value = nearest.copied().unwrap_or(0.0);
            }
        }
        if let Some(out) = state.mix.advance(true) {
            self.mix.run(&[Some(&state.joined)], out);
            activate(out);
        }
        state.spectra.rotate_left(1);
        let [_, newest] = &mut state.spectra;
        *newest = *column.spectrum;
        self.add_middle_column(state, samples);
    }

    /// Ends a clip of `length` samples and adds the last of them to `samples`.
    pub(crate) fn finish(&self, mut state: SynthesisState, length: usize, samples: &mut Vec<f32>) {
        let _absent = state.mix.advance(false);
        state.spectra.rotate_left(1);
        self.add_middle_column(&mut state, samples);
        state.write((PAD + length).saturating_sub(state.position), samples);
    }

    /// Corrects the spectrum of the middle column, adds its samples to the
    /// overlapping sums, and writes those that no later column reaches.
    fn add_middle_column(&self, state: &mut SynthesisState, samples: &mut Vec<f32>) {
        if state.mix.middle().is_none() {
            return;
        }
        self.out.run(&state.mix.columns(), &mut state.mask);
        let [real, imaginary] = &state.mask;
        let [spectrum, _] = &state.spectra;
        let bins = spectrum.iter().zip(real.iter().zip(imaginary));
        for (masked, (bin, (real, imaginary))) in state.masked.iter_mut().zip(bins) {
            *masked = bin * Complex::new(1.0 + real.tanh(), imaginary.tanh());
        }
        // The mask can leave an imaginary part in the first and the last bin,
        // which a spectrum of real samples does not have. The transform drops
        // it, and reports that.
        let _ = self.transform.process_with_scratch(
            &mut state.masked,
            &mut state.windowed,
            &mut state.scratch,
        );
        state.overlap.resize(WINDOW, (0.0, 0.0));
        let window = state.windowed.iter().zip(&self.window);
        for ((sum, squares), (sample, weight)) in state.overlap.iter_mut().zip(window) {
            let windowed = sample * TRANSFORM_GAIN * weight;
            *sum += windowed;
            let square = weight * weight;
            *squares += square;
        }
        state.write(HOP, samples);
    }
}

impl SynthesisState {
    /// Moves the next `count` sums to `samples`, except for those of the
    /// mirrored samples in front of the clip.
    fn write(&mut self, count: usize, samples: &mut Vec<f32>) {
        let mirrored = PAD.saturating_sub(self.position);
        let sums = self.overlap.drain(..count.min(self.overlap.len()));
        samples.extend(
            sums.skip(mirrored)
                .map(|(sum, squares)| sum / squares.max(1e-8)),
        );
        self.position += count;
    }
}
