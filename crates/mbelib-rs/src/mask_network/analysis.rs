// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! From the samples to the recurrence.

use std::collections::VecDeque;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use super::layers::{Conv, ConvShape, Weights, activate, gelu};
use super::{
    BINS, CHANNELS, Column, HOP, Neighbours, PAD, REDUCED_BINS, REDUCED_CHANNELS, Reduced, WINDOW,
    window,
};

/// Channels that `inp` reads: the logarithm of the magnitude, the cosine and
/// the sine of the phase, and the time of the training process, which is always
/// zero here.
const FEATURES: usize = 4;

const INP: ConvShape = ConvShape {
    inputs: FEATURES,
    outputs: CHANNELS,
    groups: 1,
    bins: 5,
    columns: 1,
    stride: 1,
    padding: 2,
};

/// Shape of `freq1` and `freq2`.
const FREQ: ConvShape = ConvShape {
    inputs: CHANNELS,
    outputs: CHANNELS,
    groups: 4,
    bins: 5,
    columns: 3,
    stride: 1,
    padding: 2,
};

const DOWN: ConvShape = ConvShape {
    inputs: CHANNELS,
    outputs: REDUCED_CHANNELS,
    groups: 1,
    bins: 4,
    columns: 1,
    stride: 4,
    padding: 0,
};

/// The transform to spectra and the layers in front of the recurrence.
pub(crate) struct Analysis {
    transform: Arc<dyn RealToComplex<f32>>,
    window: [f32; WINDOW],
    inp: Conv,
    freq1: Conv,
    freq2: Conv,
    down: Conv,
}

/// What [`Analysis`] keeps of the clip it reads.
pub(crate) struct AnalysisState {
    /// Samples received.
    received: usize,
    /// Samples from the start of the next spectrum on. The mirrored samples
    /// stand in front of the first sample once these are known.
    samples: VecDeque<f32>,
    windowed: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    /// The newest spectrum, behind the two before it.
    spectra: [[Complex<f32>; BINS]; 3],
    features: [[f32; BINS]; FEATURES],
    /// Output of `inp`.
    inp: Neighbours,
    /// Output of `freq1`, one column behind `inp`.
    freq1: Neighbours,
    /// Output of `freq2`, one column behind `freq1`.
    freq2: Vec<[f32; BINS]>,
    /// Output of `down`.
    down: Reduced,
}

impl Analysis {
    /// Weights that the layers read.
    pub(crate) const WEIGHTS: usize = INP.weights() + 2 * FREQ.weights() + DOWN.weights();

    pub(crate) fn read(weights: &mut Weights<'_>) -> Self {
        Self {
            transform: RealFftPlanner::new().plan_fft_forward(WINDOW),
            window: window(),
            inp: Conv::read(weights, INP),
            freq1: Conv::read(weights, FREQ),
            freq2: Conv::read(weights, FREQ),
            down: Conv::read(weights, DOWN),
        }
    }

    /// The state before the first sample of a clip.
    pub(crate) fn start(&self) -> AnalysisState {
        AnalysisState {
            received: 0,
            samples: VecDeque::with_capacity(2 * WINDOW),
            windowed: self.transform.make_input_vec(),
            scratch: self.transform.make_scratch_vec(),
            spectra: [[Complex::ZERO; BINS]; 3],
            features: [[0.0; BINS]; FEATURES],
            inp: Neighbours::new(),
            freq1: Neighbours::new(),
            freq2: vec![[0.0; BINS]; CHANNELS],
            down: [[0.0; REDUCED_BINS]; REDUCED_CHANNELS],
        }
    }

    /// Reads the samples that follow. Every column that is complete goes to
    /// `sink`, with the input of the recurrence.
    pub(crate) fn push(
        &self,
        state: &mut AnalysisState,
        samples: &[f32],
        sink: &mut impl FnMut(Column<'_>, &Reduced),
    ) {
        // In short blocks, so that a long clip does not pile up in the state.
        for block in samples.chunks(HOP) {
            let received = state.received + block.len();
            state.samples.extend(block);
            if (state.received..received).contains(&PAD) {
                state.mirror_start();
            }
            state.received = received;
            self.run(state, sink);
        }
    }

    /// Ends the clip. The columns that waited for more go to `sink`.
    pub(crate) fn finish(
        &self,
        mut state: AnalysisState,
        sink: &mut impl FnMut(Column<'_>, &Reduced),
    ) {
        if state.received <= PAD {
            state.mirror_start();
        }
        state.mirror_end();
        self.run(&mut state, sink);
        // Two columns wait for their neighbour, one at each of `freq1` and
        // `freq2`.
        self.step(&mut state, sink);
        self.step(&mut state, sink);
    }

    fn run(&self, state: &mut AnalysisState, sink: &mut impl FnMut(Column<'_>, &Reduced)) {
        while state.samples.len() >= WINDOW {
            self.step(state, sink);
        }
    }

    /// Moves all layers on by one column. Behind the last spectrum of the clip,
    /// the new column is absent.
    fn step(&self, state: &mut AnalysisState, sink: &mut impl FnMut(Column<'_>, &Reduced)) {
        state.spectra.rotate_left(1);
        let present = state.samples.len() >= WINDOW;
        if present {
            self.transform(state);
        }
        let [oldest, _, newest] = &state.spectra;
        if let Some(out) = state.inp.advance(present) {
            write_features(newest, &mut state.features);
            self.inp.run(&[Some(&state.features)], out);
            activate(out);
        }
        let present = state.inp.middle().is_some();
        if let Some(out) = state.freq1.advance(present) {
            run_residual(&self.freq1, &state.inp, out);
        }
        if state.freq1.middle().is_some() {
            run_residual(&self.freq2, &state.freq1, &mut state.freq2);
            self.down.run(&[Some(&state.freq2)], &mut state.down);
            activate(&mut state.down);
            let column = Column {
                spectrum: oldest,
                trunk: &state.freq2,
            };
            sink(column, &state.down);
        }
    }

    /// Transforms the next window of samples into the newest spectrum.
    fn transform(&self, state: &mut AnalysisState) {
        let window = state.samples.iter().zip(&self.window);
        for (slot, (sample, weight)) in state.windowed.iter_mut().zip(window) {
            *slot = sample * weight;
        }
        drop(state.samples.drain(..HOP));
        let [_, _, newest] = &mut state.spectra;
        // Fails for buffers of a wrong length only; these are its own.
        let _ =
            self.transform
                .process_with_scratch(&mut state.windowed, newest, &mut state.scratch);
    }
}

impl AnalysisState {
    /// Samples received.
    pub(crate) const fn received(&self) -> usize {
        self.received
    }

    /// Puts the samples behind the first one in front of it, in reverse order.
    /// A short clip has fewer than [`PAD`]; zeros stand for the others.
    fn mirror_start(&mut self) {
        for distance in 1..=PAD {
            // Each sample in front moves the clip back by one.
            let mirrored = self.samples.get(2 * distance - 1).copied();
            self.samples.push_front(mirrored.unwrap_or(0.0));
        }
    }

    /// Puts the samples before the last one behind it, in reverse order.
    fn mirror_end(&mut self) {
        for distance in 1..=PAD {
            // Each sample behind moves the clip away from the end by one.
            let index = self.samples.len().checked_sub(2 * distance);
            let mirrored = index
                .filter(|_| distance < self.received)
                .and_then(|index| self.samples.get(index))
                .copied();
            self.samples.push_back(mirrored.unwrap_or(0.0));
        }
    }
}

/// Runs a layer whose output is added to its input.
fn run_residual(layer: &Conv, input: &Neighbours, out: &mut [[f32; BINS]]) {
    layer.run(&input.columns(), out);
    let input = input.middle().unwrap_or_default().as_flattened();
    for (out, input) in out.as_flattened_mut().iter_mut().zip(input) {
        *out = gelu(*out) + input;
    }
}

/// Writes the [`FEATURES`] of a spectrum, except for the time.
fn write_features(spectrum: &[Complex<f32>; BINS], features: &mut [[f32; BINS]; FEATURES]) {
    let [magnitudes, cosines, sines, _] = features;
    let features = magnitudes.iter_mut().zip(cosines).zip(sines);
    for (bin, ((magnitude, cosine), sine)) in spectrum.iter().zip(features) {
        let norm = bin.norm().max(1e-6);
        *magnitude = norm.ln();
        *cosine = bin.re / norm;
        *sine = bin.im / norm;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Layers without any effect.
    fn analysis() -> Analysis {
        let file = vec![0; size_of::<f32>() * Analysis::WEIGHTS];
        Analysis::read(&mut Weights::new(&file))
    }

    #[test]
    fn a_long_block_does_not_grow_the_state() {
        let analysis = analysis();
        let mut state = analysis.start();
        let capacity = state.samples.capacity();
        let mut columns = 0;
        analysis.push(&mut state, &[0.5; 4096], &mut |_, _| columns += 1);
        // 63 spectra are complete, and two of them wait for a neighbour.
        assert_eq!(columns, 61, "columns of 4096 samples");
        assert_eq!(state.samples.capacity(), capacity, "room for samples");
    }

    #[test]
    fn a_clip_has_a_column_for_every_64_samples_and_one_behind_them() {
        let analysis = analysis();
        for length in [0, 1, 63, 64, 127, 128, 129, 4096] {
            let mut columns = 0;
            let mut state = analysis.start();
            analysis.push(&mut state, &vec![0.5; length], &mut |_, _| columns += 1);
            analysis.finish(state, &mut |_, _| columns += 1);
            assert_eq!(columns, length / 64 + 1, "columns of {length} samples");
        }
    }

    #[test]
    fn silence_has_finite_features() {
        let mut features = [[0.0; BINS]; FEATURES];
        write_features(&[Complex::ZERO; BINS], &mut features);
        let values = features.as_flattened();
        assert!(values.iter().all(|value| value.is_finite()), "{values:?}");
    }

    #[test]
    fn a_clip_is_mirrored_at_both_ends() {
        let mut state = analysis().start();
        state.samples.extend([1.0, 2.0, 3.0]);
        state.received = 3;
        state.mirror_start();
        state.mirror_end();
        let mut expected = vec![0.0; PAD - 2];
        expected.extend([3.0, 2.0, 1.0, 2.0, 3.0, 2.0, 1.0]);
        expected.resize(2 * PAD + 3, 0.0);
        assert_eq!(state.samples, expected, "zeros where the clip is too short");
    }
}
