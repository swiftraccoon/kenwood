// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Improves the sound of whole decoded recordings.
//!
//! A neural network multiplies each frequency with a complex factor near one,
//! which changes its strength and its phase a little. It was trained on frames
//! decoded by this crate and by a reference decoder. It reads a recording in
//! both directions, so it needs all of it; for sound as it arrives use
//! [`enhance_live`](crate::enhance_live).
//!
//! ```
//! use mbelib_rs::enhance_wave::WaveEnhancer;
//!
//! let decoded = vec![0_i16; 8_000]; // one second at 8 kHz
//! let improved = WaveEnhancer::new().process(&decoded);
//! assert_eq!(improved.len(), decoded.len());
//! ```

use crate::mask_network::{
    Analysis, CHANNELS, Column, Gru, RECURRENCE_OUT, Reduced, SHORTEST_CLIP, Synthesis, Weights,
};
use crate::{sample_to_f32, sample_to_i16};

/// Values that the recurrence carries over in each direction.
const HIDDEN: usize = RECURRENCE_OUT / 2;

/// Bytes of the model file.
const MODEL_BYTES: usize =
    size_of::<f32>() * (Analysis::WEIGHTS + 2 * Gru::<HIDDEN>::WEIGHTS + Synthesis::WEIGHTS);

/// Weights of the trained network. `model.layout.txt` lists their order.
static MODEL: &[u8; MODEL_BYTES] = include_bytes!("model.bin");

/// Improves the sound of decoded recordings. One serves any number of them.
pub struct WaveEnhancer {
    analysis: Analysis,
    forward: Gru<HIDDEN>,
    backward: Gru<HIDDEN>,
    synthesis: Synthesis,
}

impl std::fmt::Debug for WaveEnhancer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaveEnhancer").finish_non_exhaustive()
    }
}

impl Default for WaveEnhancer {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveEnhancer {
    /// Reads the weights, about 2.6 MB, from the model in the crate.
    #[must_use]
    pub fn new() -> Self {
        let mut weights = Weights::new(MODEL);
        // The fields are read in this order, which is that of the file.
        Self {
            analysis: Analysis::read(&mut weights),
            forward: Gru::read(&mut weights),
            backward: Gru::read(&mut weights),
            synthesis: Synthesis::read(&mut weights),
        }
    }

    /// Improves a recording of mono sound at 8 kHz.
    ///
    /// The result has as many samples. A recording of fewer than 512 samples
    /// (64 ms) comes back unchanged. While it works, this holds about 4 MB for
    /// each second of the recording.
    #[must_use]
    pub fn process(&self, pcm: &[i16]) -> Vec<i16> {
        if pcm.len() < SHORTEST_CLIP {
            return pcm.to_vec();
        }
        let samples: Vec<f32> = pcm.iter().copied().map(sample_to_f32).collect();
        let enhanced = self.enhance(&samples);
        enhanced.into_iter().map(sample_to_i16).collect()
    }

    fn enhance(&self, samples: &[f32]) -> Vec<f32> {
        let mut spectra = Vec::new();
        let mut trunks = Vec::new();
        let mut inputs = Vec::new();
        let mut keep = |column: Column<'_>, input: &Reduced| {
            spectra.push(*column.spectrum);
            trunks.extend_from_slice(column.trunk);
            inputs.push(*input);
        };
        let mut state = self.analysis.start();
        self.analysis.push(&mut state, samples, &mut keep);
        self.analysis.finish(state, &mut keep);

        let mut outputs = vec![[[0.0; HIDDEN]; 2]; inputs.len()];
        let mut hidden = [0.0; HIDDEN];
        for (input, [forward, _]) in inputs.iter().zip(&mut outputs) {
            self.forward.step(input, &mut hidden);
            *forward = hidden;
        }
        let mut hidden = [0.0; HIDDEN];
        for (input, [_, backward]) in inputs.iter().zip(&mut outputs).rev() {
            self.backward.step(input, &mut hidden);
            *backward = hidden;
        }

        let mut state = self.synthesis.start();
        let mut enhanced = Vec::with_capacity(samples.len());
        let columns = spectra.iter().zip(trunks.as_chunks::<CHANNELS>().0);
        for ((spectrum, trunk), output) in columns.zip(&outputs) {
            let column = Column { spectrum, trunk };
            let output = output.as_flattened();
            self.synthesis
                .push(&mut state, column, output, &mut enhanced);
        }
        self.synthesis.finish(state, samples.len(), &mut enhanced);
        enhanced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask_network::reference::{Reference, assert_near};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn reference() -> Result<Reference, Box<dyn std::error::Error>> {
        Reference::read(include_bytes!("../../tests/fixtures/wave_testvec.bin"))
    }

    #[test]
    fn the_output_is_that_of_the_training_framework() -> TestResult {
        let Reference { clip, enhanced } = reference()?;
        assert_near(&WaveEnhancer::new().enhance(&clip), &enhanced);
        Ok(())
    }

    #[test]
    fn clips_of_any_length_keep_it() -> TestResult {
        let Reference { clip, .. } = reference()?;
        let enhancer = WaveEnhancer::new();
        for length in [0, 1, 2, 64, 128, 129, 200] {
            let clip = clip.get(..length).ok_or("a longer reference")?;
            assert_eq!(enhancer.enhance(clip).len(), length, "one sample for each");
        }
        Ok(())
    }

    #[test]
    fn clips_are_enhanced_from_512_samples_on() -> TestResult {
        let Reference { clip, .. } = reference()?;
        let clip: Vec<i16> = clip.into_iter().map(sample_to_i16).collect();
        let enhancer = WaveEnhancer::new();
        let short = clip.get(..511).ok_or("a longer reference")?;
        assert_eq!(enhancer.process(short), short, "511 samples are unchanged");

        let clip = clip.get(..512).ok_or("a longer reference")?;
        let samples: Vec<f32> = clip.iter().copied().map(sample_to_f32).collect();
        let expected = enhancer.enhance(&samples);
        let expected: Vec<i16> = expected.into_iter().map(sample_to_i16).collect();
        assert_eq!(enhancer.process(clip), expected, "512 samples are enhanced");
        assert_ne!(expected, clip, "enhanced samples differ from the clip");
        Ok(())
    }
}
