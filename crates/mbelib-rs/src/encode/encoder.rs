// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The encoder, a port of OP25's `ambe_encoder.cc`. These are its steps:
//!
//! 1. [`analyze_kernel`] removes the offset, filters the sound and makes its
//!    spectrum.
//! 2. [`PitchTracker`] finds the pitch.
//! 3. [`detect_vuv_and_sa_kernel`] decides which bands are voiced and measures
//!    the amplitude of each harmonic.
//! 4. [`quantize_kernel`] chooses the indices `b0` to `b8` and gives their 49
//!    data bits.
//! 5. [`ecc_encode`] makes the four codewords.
//! 6. [`pack_kernel`] adds the random sequence to the second one and puts the
//!    72 bits in the order in which they are sent.
//!
//! The examples `validate_*_vs_op25` compare each step with OP25.

use realfft::num_complex::Complex;

use crate::PcmFrame;
use crate::ecc::ecc_encode;
use crate::encode::analyze::{FftPlan, analyze_kernel};
use crate::encode::pack::pack_kernel;
use crate::encode::pitch::{PITCH_CANDIDATES, PitchTracker, compute_e_p_kernel};
use crate::encode::quantize::quantize_kernel;
use crate::encode::state::{EncoderBuffers, FFT_LENGTH, FRAME, InputFilter};
use crate::encode::vuv::{VuvState, detect_vuv_and_sa_kernel};
use crate::unpack::AMBE_FRAME_BITS;

/// Whether the encoder waits for later frames before it decides on a pitch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PitchTracking {
    /// It does not wait: each call returns the frame of the sound it was given.
    #[default]
    SingleFrame,
    /// It waits for two frames, 40 ms, to avoid taking twice or half the pitch
    /// period.
    Lookahead,
}

/// Choices for [`AmbeEncoder::with_options`]. Every combination is valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EncoderOptions {
    /// Whether to wait for later frames.
    pub pitch_tracking: PitchTracking,
    /// The filter for the sound.
    pub input_filter: InputFilter,
}

/// What the encoder needs to know of the frame before.
struct Quantizer {
    prev_log2_ml: [f32; 57],
    prev_l: usize,
    prev_gamma: f32,
    vuv_state: VuvState,
}

impl Quantizer {
    const fn new() -> Self {
        Self {
            prev_log2_ml: [0.0; 57],
            prev_l: 0,
            prev_gamma: 0.0,
            vuv_state: VuvState::new(),
        }
    }
}

/// A frame that waits for the two after it, for [`PitchTracking::Lookahead`].
struct FrameSlot {
    e_p: [f32; PITCH_CANDIDATES],
    fft_out: [Complex<f32>; 129],
}

/// Encodes the sound of one transmission.
///
/// Make one encoder for each transmission and give it the frames in their
/// order.
///
/// The encoder is experimental: no radio has been shown to play its frames. A
/// decoded voice is between 3 % lower and 8 % higher than the original, and
/// differences in loudness double: a voice that is 5 dB quieter comes back 10
/// dB quieter.
///
/// ```
/// use mbelib_rs::{AmbeEncoder, PcmFrame};
///
/// let mut encoder = AmbeEncoder::new();
/// let sound = PcmFrame::new([0.0; 160])?;
/// let silence = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// assert_eq!(encoder.encode_frame(&sound), silence);
/// # Ok::<(), mbelib_rs::PcmError>(())
/// ```
pub struct AmbeEncoder {
    bufs: EncoderBuffers,
    plan: FftPlan,
    pitch: PitchTracker,
    /// The spectrum of the newest frame.
    fft_out: [Complex<f32>; 129],
    quantizer: Quantizer,
    /// The last two frames, for [`PitchTracking::Lookahead`].
    pending: Option<Vec<FrameSlot>>,
}

/// Sound with less confidence in its pitch than this is sent as
/// [`AMBE_SILENCE`].
const SILENCE_CONFIDENCE: f32 = 0.05;

/// The frame for silence, `NULL_AMBE_DATA_BYTES` in
/// `MMDVMHost/DStarDefines.h:44`.
const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

impl AmbeEncoder {
    /// Makes an encoder with [`PitchTracking::SingleFrame`] and
    /// [`InputFilter::Reference`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(EncoderOptions::default())
    }

    /// Makes an encoder with other choices.
    ///
    /// With [`PitchTracking::Lookahead`] the first two calls of
    /// [`Self::encode_frame`] return a frame of silence, and every later call the
    /// frame of the sound two calls before. The last two frames of a transmission
    /// come out only after two more, for example of silence.
    #[must_use]
    pub fn with_options(options: EncoderOptions) -> Self {
        Self {
            bufs: EncoderBuffers::with_input_filter(options.input_filter),
            plan: FftPlan::new(),
            pitch: PitchTracker::new(),
            fft_out: [Complex::new(0.0, 0.0); 129],
            quantizer: Quantizer::new(),
            pending: match options.pitch_tracking {
                PitchTracking::SingleFrame => None,
                PitchTracking::Lookahead => Some(Vec::with_capacity(2)),
            },
        }
    }

    /// Makes an encoder with [`PitchTracking::Lookahead`] and
    /// [`InputFilter::Reference`]; see [`Self::with_options`].
    #[must_use]
    pub fn new_with_lookahead() -> Self {
        Self::with_options(EncoderOptions {
            pitch_tracking: PitchTracking::Lookahead,
            ..EncoderOptions::default()
        })
    }

    /// The choices that the encoder was made with.
    #[must_use]
    pub const fn options(&self) -> EncoderOptions {
        EncoderOptions {
            pitch_tracking: if self.pending.is_some() {
                PitchTracking::Lookahead
            } else {
                PitchTracking::SingleFrame
            },
            input_filter: self.bufs.input_filter(),
        }
    }
}

impl Quantizer {
    /// Starts again after a frame of silence, with 14 harmonics that have no
    /// amplitude and no gain.
    ///
    /// This is not what a decoder has then: it has the amplitudes and the gain of
    /// [`AMBE_SILENCE`], whose index `b2` is 4. So it makes another sound of the
    /// next frame than the encoder expects.
    const fn reset_prev_state_after_silence(&mut self) {
        self.prev_log2_ml = [0.0_f32; 57];
        self.prev_l = 14;
        self.prev_gamma = 0.0;
    }
}

impl AmbeEncoder {
    /// Encodes the next 20 ms of sound.
    ///
    /// Sound without any pitch, such as silence, becomes the frame that
    /// `MMDVMHost` sends for silence.
    pub fn encode_frame(&mut self, pcm: &PcmFrame) -> [u8; 9] {
        analyze_kernel(
            pcm.samples(),
            &mut self.bufs,
            &mut self.plan,
            &mut self.fft_out,
        );

        let Some(pending) = self.pending.as_mut() else {
            let pitch = self.pitch.estimate_kernel(&self.bufs.pitch_est_buf);
            return self.quantizer.quantize_from_fft(&self.fft_out, pitch);
        };
        let slot = FrameSlot {
            e_p: compute_e_p_kernel(&self.bufs.pitch_est_buf),
            fft_out: self.fft_out,
        };
        if pending.len() < 2 {
            pending.push(slot);
            self.quantizer.reset_prev_state_after_silence();
            return AMBE_SILENCE;
        }

        // This call encodes the oldest of three frames. The two after it help to find
        // its pitch.
        let pitch = if let [n_minus_2, n_minus_1, ..] = pending.as_slice() {
            self.pitch
                .estimate_with_lookahead_kernel(&n_minus_2.e_p, &n_minus_1.e_p, &slot.e_p)
        } else {
            unreachable!("pending holds two slots after the `< 2` early return above")
        };
        let oldest = pending.remove(0);
        pending.push(slot);

        self.quantizer.quantize_from_fft(&oldest.fft_out, pitch)
    }
}

impl Quantizer {
    /// Encodes a frame from its spectrum and its pitch.
    fn quantize_from_fft(
        &mut self,
        fft_out: &[Complex<f32>],
        pitch: crate::encode::pitch::PitchEstimate,
    ) -> [u8; 9] {
        if pitch.confidence < SILENCE_CONFIDENCE {
            self.reset_prev_state_after_silence();
            return AMBE_SILENCE;
        }

        #[expect(clippy::cast_precision_loss, reason = "256 is exact in f32")]
        let f0_bin = FFT_LENGTH as f32 / pitch.period_samples;
        // The decision about the voicing needs the error of the chosen period.
        let e_p = (1.0 - pitch.confidence).clamp(0.0, 1.0);
        let (vuv, amps) = detect_vuv_and_sa_kernel(fft_out, f0_bin, &mut self.vuv_state, e_p);

        let prev = crate::encode::quantize::PrevFrameState {
            log2_ml: self.prev_log2_ml,
            l: self.prev_l,
            prev_gamma: self.prev_gamma,
        };
        let outcome = quantize_kernel(pitch, vuv, &amps, &prev);
        self.prev_log2_ml = outcome.prev_log2_ml;
        self.prev_l = outcome.prev_l;
        self.prev_gamma = outcome.prev_gamma;
        let ambe_d = outcome.ambe_d;

        let mut ambe_fr = [0u8; AMBE_FRAME_BITS];
        ecc_encode(&ambe_d, &mut ambe_fr);
        // `pack_kernel` adds the random sequence to C1.
        pack_kernel(&ambe_fr)
    }
}

impl AmbeEncoder {
    /// Encodes the next 20 ms of 16-bit sound, as [`Self::encode_frame`] does.
    pub fn encode_frame_i16(&mut self, pcm: &[i16; FRAME]) -> [u8; 9] {
        self.encode_frame(&PcmFrame::from(*pcm))
    }
}

impl Default for AmbeEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AmbeEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmbeEncoder").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AmbeDecoder, PcmError, decode_trace, sample_to_f32};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// One frame of a steady sound with four harmonics.
    fn vowel(frame: usize, pitch_hz: f32) -> Result<PcmFrame, PcmError> {
        PcmFrame::new(std::array::from_fn(|i| {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a number below 8000 is exact in f32"
            )]
            let time = (frame * FRAME + i) as f32 / 8000.0;
            let phase = time * pitch_hz * std::f32::consts::TAU;
            [(1.0, 0.4), (2.0, 0.24), (3.0, 0.14), (4.0, 0.08)]
                .map(|(harmonic, amplitude)| amplitude * (harmonic * phase).sin())
                .iter()
                .sum()
        }))
    }

    #[test]
    fn silence_becomes_the_frame_for_silence() -> TestResult {
        let silence = PcmFrame::new([0.0; FRAME])?;
        assert_eq!(AmbeEncoder::new().encode_frame(&silence), AMBE_SILENCE);
        Ok(())
    }

    /// These pitches come out between 1 % too low and 6 % too high, see
    /// [`crate::encode::pitch_quant`]. The first five frames are left out, since
    /// the encoder needs them to find the pitch.
    #[test]
    fn the_decoder_gets_the_pitch() -> TestResult {
        for pitch_hz in [80.0, 120.0, 150.0, 200.0, 300.0, 370.0] {
            let mut encoder = AmbeEncoder::new();
            for frame in 0..50 {
                let trace = decode_trace(&encoder.encode_frame(&vowel(frame, pitch_hz)?));
                let decoded = trace.angular_frequency_rad() / std::f32::consts::TAU * 8000.0;
                assert!(
                    frame < 5 || (-0.02..0.07).contains(&(decoded / pitch_hz - 1.0)),
                    "{pitch_hz} Hz became {decoded} Hz in frame {frame}"
                );
            }
        }
        Ok(())
    }

    /// The power of the sound is 0.12.
    #[test]
    fn the_decoded_sound_is_about_as_loud() -> TestResult {
        let mut encoder = AmbeEncoder::new();
        let mut decoder = AmbeDecoder::new();
        for frame in 0..30 {
            let sound = decoder.decode_frame(&encoder.encode_frame(&vowel(frame, 150.0)?));
            let power = sound.map(|sample| sample_to_f32(sample).powi(2));
            let power = power.iter().sum::<f32>() / 160.0;
            assert!(
                frame < 10 || (0.02..0.3).contains(&power),
                "power {power} in frame {frame}"
            );
        }
        Ok(())
    }
}
