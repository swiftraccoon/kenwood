// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Improves decoded sound while it arrives.
//!
//! The network is that of [`enhance_wave`](crate::enhance_wave), except that it
//! reads the sound in one direction only. A [`LiveWaveEnhancer`] holds the
//! trained weights and begins a [`LiveWaveStream`] for each transmission.
//!
//! ```
//! use mbelib_rs::AmbeDecoder;
//! use mbelib_rs::enhance_live::LiveWaveEnhancer;
//!
//! let enhancer = LiveWaveEnhancer::new();
//! let received = [[0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8]; 10];
//!
//! let mut decoder = AmbeDecoder::new();
//! let mut stream = enhancer.stream();
//! let mut improved = Vec::new();
//! for frame in received {
//!     improved.extend(stream.push(&decoder.decode_frame(&frame)));
//! }
//! improved.extend(stream.finish()); // the transmission has ended
//! assert_eq!(improved.len(), received.len());
//! ```
//!
//! # Delay
//!
//! A frame comes out when the third one after it goes in: 60 ms late. The
//! network needs up to 447 samples (56 ms) behind a sample for its final value:
//!
//! - 128 samples, because the sample is the middle of a spectrum of 256;
//! - 192 samples, because three layers see one column of 64 samples ahead;
//! - up to 127 samples, because every sample is in several spectra.
//!
//! A receiver that collects as much sound before it begins to play adds no
//! further delay.

use std::sync::Arc;

use crate::mask_network::{
    Analysis, AnalysisState, Gru, RECURRENCE_OUT, SHORTEST_CLIP, Synthesis, SynthesisState, Weights,
};
use crate::{PCM_FRAME_SAMPLES, sample_to_f32, sample_to_i16};

/// Bytes of the model file.
const MODEL_BYTES: usize =
    size_of::<f32>() * (Analysis::WEIGHTS + Gru::<RECURRENCE_OUT>::WEIGHTS + Synthesis::WEIGHTS);

/// Weights of the trained network. `model.layout.txt` lists their order.
static MODEL: &[u8; MODEL_BYTES] = include_bytes!("model.bin");

struct Model {
    analysis: Analysis,
    recurrence: Gru<RECURRENCE_OUT>,
    synthesis: Synthesis,
}

/// Weights of the network, shared by all streams that it begins.
#[derive(Clone)]
pub struct LiveWaveEnhancer {
    model: Arc<Model>,
}

impl std::fmt::Debug for LiveWaveEnhancer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveWaveEnhancer").finish_non_exhaustive()
    }
}

impl Default for LiveWaveEnhancer {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveWaveEnhancer {
    /// Reads the weights, about 3 MB, from the model in the crate.
    #[must_use]
    pub fn new() -> Self {
        let mut weights = Weights::new(MODEL);
        // The fields are read in this order, which is that of the file.
        let model = Model {
            analysis: Analysis::read(&mut weights),
            recurrence: Gru::read(&mut weights),
            synthesis: Synthesis::read(&mut weights),
        };
        Self {
            model: Arc::new(model),
        }
    }

    /// Begins a stream.
    #[must_use]
    pub fn stream(&self) -> LiveWaveStream {
        LiveWaveStream {
            analysis: self.model.analysis.start(),
            hidden: [0.0; RECURRENCE_OUT],
            synthesis: self.model.synthesis.start(),
            enhanced: Vec::new(),
            beginning: Vec::new(),
            model: Arc::clone(&self.model),
        }
    }
}

/// Enhances one stream of 20 ms frames from the decoder, 8 kHz mono.
///
/// As many frames come out as go in, three frames late. What a stream keeps
/// does not grow with its length.
pub struct LiveWaveStream {
    model: Arc<Model>,
    analysis: AnalysisState,
    /// Output of the recurrence for the last column.
    hidden: [f32; RECURRENCE_OUT],
    synthesis: SynthesisState,
    /// Enhanced samples that do not fill a frame yet.
    enhanced: Vec<f32>,
    /// The first frames as they came, in case that no more follow.
    beginning: Vec<[i16; PCM_FRAME_SAMPLES]>,
}

impl std::fmt::Debug for LiveWaveStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveWaveStream")
            .field("samples_received", &self.analysis.received())
            .finish_non_exhaustive()
    }
}

impl LiveWaveStream {
    /// Takes the next frame and returns the one that came three frames before
    /// it, enhanced. The first three calls return `None`.
    #[must_use]
    pub fn push(&mut self, frame: &[i16; PCM_FRAME_SAMPLES]) -> Option<[i16; PCM_FRAME_SAMPLES]> {
        if self.analysis.received() < SHORTEST_CLIP {
            self.beginning.push(*frame);
        }
        self.advance(&frame.map(sample_to_f32));
        let frame = self.enhanced.first_chunk()?.map(sample_to_i16);
        drop(self.enhanced.drain(..PCM_FRAME_SAMPLES));
        Some(frame)
    }

    /// Ends the stream and returns the frames that are still in it, which are the
    /// last three.
    ///
    /// A stream of fewer than four frames gives them all back unchanged.
    #[must_use]
    pub fn finish(self) -> Vec<[i16; PCM_FRAME_SAMPLES]> {
        if self.analysis.received() < SHORTEST_CLIP {
            return self.beginning;
        }
        let samples = self.finish_samples();
        let (frames, _) = samples.as_chunks();
        frames
            .iter()
            .map(|frame| frame.map(sample_to_i16))
            .collect()
    }

    /// Reads samples and adds those that are final to the enhanced ones.
    fn advance(&mut self, samples: &[f32]) {
        let model = &self.model;
        model
            .analysis
            .push(&mut self.analysis, samples, &mut |column, input| {
                model.recurrence.step(input, &mut self.hidden);
                model.synthesis.push(
                    &mut self.synthesis,
                    column,
                    &self.hidden,
                    &mut self.enhanced,
                );
            });
    }

    /// Ends the stream and returns the enhanced samples that did not leave it.
    fn finish_samples(self) -> Vec<f32> {
        let Self {
            model,
            analysis,
            mut hidden,
            mut synthesis,
            mut enhanced,
            beginning: _,
        } = self;
        let length = analysis.received();
        model.analysis.finish(analysis, &mut |column, input| {
            model.recurrence.step(input, &mut hidden);
            model
                .synthesis
                .push(&mut synthesis, column, &hidden, &mut enhanced);
        });
        model.synthesis.finish(synthesis, length, &mut enhanced);
        enhanced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask_network::reference::{Reference, assert_near};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn reference() -> Result<Reference, Box<dyn std::error::Error>> {
        Reference::read(include_bytes!("../../tests/fixtures/wave_live_testvec.bin"))
    }

    /// The enhanced samples of a stream that gets `clip` in blocks.
    fn enhance(mut stream: LiveWaveStream, clip: &[f32], block: usize) -> Vec<f32> {
        for samples in clip.chunks(block) {
            stream.advance(samples);
        }
        stream.finish_samples()
    }

    #[test]
    fn the_output_is_that_of_the_training_framework() -> TestResult {
        let Reference { clip, enhanced } = reference()?;
        let output = enhance(LiveWaveEnhancer::new().stream(), &clip, clip.len());
        assert_near(&output, &enhanced);
        Ok(())
    }

    #[test]
    fn blocks_of_any_size_give_the_same_samples() -> TestResult {
        let Reference { clip, .. } = reference()?;
        let enhancer = LiveWaveEnhancer::new();
        for length in [1, 64, 128, 129, 500, 1000] {
            let clip = clip.get(..length).ok_or("a longer reference")?;
            let whole = enhance(enhancer.stream(), clip, length);
            assert_eq!(whole.len(), length, "one sample for each");
            for block in [1, 160, 313] {
                assert_eq!(
                    enhance(enhancer.stream(), clip, block),
                    whole,
                    "{length} samples in blocks of {block}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn frames_come_out_three_frames_late() -> TestResult {
        let Reference { clip, .. } = reference()?;
        let (frames, _) = clip.as_chunks::<PCM_FRAME_SAMPLES>();
        let frames: Vec<_> = frames.iter().map(|f| f.map(sample_to_i16)).collect();
        let enhancer = LiveWaveEnhancer::new();
        for length in [4, 5, 12, frames.len()] {
            let frames = frames.get(..length).ok_or("a longer reference")?;
            let clip: Vec<f32> = frames
                .as_flattened()
                .iter()
                .copied()
                .map(sample_to_f32)
                .collect();
            let expected = enhance(enhancer.stream(), &clip, PCM_FRAME_SAMPLES);
            let expected: Vec<i16> = expected.into_iter().map(sample_to_i16).collect();

            let mut stream = enhancer.stream();
            let mut output = Vec::new();
            for (index, frame) in frames.iter().enumerate() {
                output.extend(stream.push(frame));
                assert_eq!(output.len(), index.saturating_sub(2), "after frame {index}");
            }
            output.extend(stream.finish());
            assert_eq!(
                output.as_flattened(),
                expected,
                "a stream of {length} frames"
            );
        }
        Ok(())
    }

    #[test]
    fn fewer_than_four_frames_come_back_unchanged() -> TestResult {
        let Reference { clip, .. } = reference()?;
        let (frames, _) = clip.as_chunks::<PCM_FRAME_SAMPLES>();
        let frames: Vec<_> = frames.iter().map(|f| f.map(sample_to_i16)).collect();
        let enhancer = LiveWaveEnhancer::new();
        for length in 0..4 {
            let frames = frames.get(..length).ok_or("a longer reference")?;
            let mut stream = enhancer.stream();
            for frame in frames {
                assert_eq!(stream.push(frame), None, "{length} frames");
            }
            assert_eq!(stream.finish(), frames, "{length} frames");
        }
        Ok(())
    }
}
