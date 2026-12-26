// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later
//
// See ../LICENSE for full attribution including upstream copyrights from
// szechyjs's mbelib and DSD projects (both originally ISC-licensed,
// redistributed here under GPL-2.0-or-later as permitted by ISC) and
// JMBE-compatible algorithm ports adapted from arancormonk/mbelib-neo
// (also GPL-2.0-or-later).

#![doc = include_str!("../README.md")]

// Only the tests of the encoder use `proptest`.
#[cfg(all(test, not(feature = "encoder")))]
use proptest as _;
use wide::{f32x4, i32x4};

use frame::CorrectedFrame;
use history::{History, Outcome};
use params::MbeParams;
use synthesize::FRAME_SAMPLES;

#[cfg(feature = "kenwood-tables")]
pub use encode::kenwood;
#[cfg(feature = "encoder")]
pub use encode::{AmbeEncoder, EncoderOptions, InputFilter, PitchTracking, stages};
pub use fade::StreamFade;
pub use pcm::{PCM_FRAME_SAMPLES, PcmError, PcmFrame, sample_to_f32, sample_to_i16};

mod adaptive;
mod decode;
mod ecc;
#[cfg(feature = "encoder")]
mod encode;
mod enhance;
#[cfg(feature = "wave-enhance")]
pub mod enhance_live;
#[cfg(feature = "wave-enhance")]
pub mod enhance_wave;
mod fade;
mod frame;
mod history;
#[cfg(feature = "wave-enhance")]
mod mask_network;
mod math;
mod params;
mod pcm;
mod synthesize;
mod tables;
mod unpack;
mod unvoiced_fft;

/// The bits and parameters of one frame, read by [`decode_trace`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeTrace {
    parameters: [usize; 9],
    angular_frequency_rad: f32,
    harmonics: usize,
    data_bits: [u8; 49],
}

impl DecodeTrace {
    /// The codebook indices `b0` to `b8`: pitch, voicing, gain and six for the
    /// spectrum.
    #[must_use]
    pub const fn parameters(self) -> [usize; 9] {
        self.parameters
    }
    /// The pitch that the decoder uses, in radians per sample; zero for an
    /// erasure or a tone.
    #[must_use]
    pub const fn angular_frequency_rad(self) -> f32 {
        self.angular_frequency_rad
    }
    /// How many harmonics the decoder uses: 9 to 56, and 14 for silence; zero for
    /// an erasure or a tone.
    #[must_use]
    pub const fn harmonics(self) -> usize {
        self.harmonics
    }
    /// The 49 data bits after error correction, one byte (0 or 1) each.
    #[must_use]
    pub const fn data_bits(self) -> [u8; 49] {
        self.data_bits
    }
}

/// Reads the bits and parameters of one frame, to compare two decoders.
///
/// The result depends only on the nine bytes, and every nine bytes are a valid
/// input. If two decoders give different [`DecodeTrace::data_bits`], their
/// error correction differs; if only the [`DecodeTrace::parameters`] differ,
/// their reading of the bits does.
///
/// ```
/// let silence = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// let trace = mbelib_rs::decode_trace(&silence);
/// assert_eq!(trace.parameters(), [124, 0, 4, 165, 41, 10, 7, 7, 10]);
/// assert_eq!(trace.harmonics(), 14);
/// ```
#[must_use]
pub fn decode_trace(ambe: &[u8; 9]) -> DecodeTrace {
    let data_bits = CorrectedFrame::read(ambe).data;
    let parameters = frame::parameters(&data_bits);
    let [b0, ..] = parameters;
    let (f0, harmonics) = match decode::frame_kind(b0) {
        FrameKind::Voice => decode::pitch(b0),
        FrameKind::Erasure | FrameKind::Tone => (0.0, 0),
    };
    DecodeTrace {
        parameters,
        angular_frequency_rad: f0 * std::f32::consts::TAU,
        harmonics,
        data_bits,
    }
}

/// What a frame carries, as its first codebook index `b0` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Speech, or silence (`b0` 124 and 125).
    Voice,
    /// A frame that its sender marks as lost (`b0` 120 to 123).
    Erasure,
    /// A tone (`b0` 126 and 127), which a DVSI encoder sends for a pure tone.
    Tone,
}

/// How damaged a frame arrived and what it carries, read by [`frame_fec`].
///
/// The counts are of the 24 data bits in the two protected codewords, C0 and
/// C1. A wrong check bit does not count, and errors in the other data bits
/// cannot be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameFec {
    /// Corrected data bits in C0: 0 to 3.
    pub c0_errors: u32,
    /// Corrected data bits in C0 and C1: 0 to 6. The decoder does not use a voice
    /// frame with more than three.
    pub total_errors: u32,
    /// What the frame carries.
    pub kind: FrameKind,
}

/// Counts the bits that error correction changes in one frame, a measure of the
/// signal's quality.
///
/// The result depends only on the nine bytes.
///
/// ```
/// use mbelib_rs::{FrameKind, frame_fec};
///
/// let mut frame = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// assert_eq!(frame_fec(&frame).total_errors, 0);
/// frame[0] ^= 0x80; // a bit that was received wrong
/// let damaged = frame_fec(&frame);
/// assert_eq!((damaged.total_errors, damaged.kind), (1, FrameKind::Voice));
/// ```
#[must_use]
pub fn frame_fec(ambe: &[u8; 9]) -> FrameFec {
    let frame = CorrectedFrame::read(ambe);
    let [b0, ..] = frame::parameters(&frame.data);
    FrameFec {
        c0_errors: frame.c0_errors,
        total_errors: frame.total_errors,
        kind: decode::frame_kind(b0),
    }
}

/// The most harmonics that a frame can have.
pub const PARAM_BANDS: usize = 56;

/// The speech model of one frame: pitch, and voicing and strength of each
/// harmonic. Read by [`AmbeParamExtractor`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameParams {
    f0_hz: f32,
    harmonics: usize,
    kind: FrameKind,
    voiced: [bool; PARAM_BANDS],
    amplitudes: [f32; PARAM_BANDS],
    fec_errors: u32,
    repeated: bool,
}

impl FrameParams {
    /// The pitch in hertz; zero for an erasure, a tone, and a frame that is lost
    /// for the fourth time in a row.
    #[must_use]
    pub const fn f0_hz(&self) -> f32 {
        self.f0_hz
    }
    /// How many entries of [`Self::voiced`] and [`Self::amplitudes`] are in use:
    /// 9 to 56, or zero where [`Self::f0_hz`] is zero.
    #[must_use]
    pub const fn harmonics(&self) -> usize {
        self.harmonics
    }
    /// What the frame carries.
    #[must_use]
    pub const fn kind(&self) -> FrameKind {
        self.kind
    }
    /// Whether each harmonic is voiced (true) or noise (false).
    #[must_use]
    pub const fn voiced(&self) -> &[bool; PARAM_BANDS] {
        &self.voiced
    }
    /// The strength of each harmonic, on a linear scale.
    #[must_use]
    pub const fn amplitudes(&self) -> &[f32; PARAM_BANDS] {
        &self.amplitudes
    }
    /// The corrected bits of the frame, as [`FrameFec::total_errors`] counts
    /// them; zero for a frame that did not arrive.
    #[must_use]
    pub const fn fec_errors(&self) -> u32 {
        self.fec_errors
    }
    /// Whether these are the values of the frame before, because this one had more
    /// than three corrected bits or did not arrive.
    #[must_use]
    pub const fn repeated(&self) -> bool {
        self.repeated
    }
    const fn empty(kind: FrameKind, fec_errors: u32) -> Self {
        Self {
            f0_hz: 0.0,
            harmonics: 0,
            kind,
            voiced: [false; PARAM_BANDS],
            amplitudes: [0.0; PARAM_BANDS],
            fec_errors,
            repeated: false,
        }
    }
}

/// Reads the speech model of each frame without making sound.
///
/// Like [`AmbeDecoder`], it needs one extractor for each transmission and the
/// frames in their order, and it treats damaged and lost frames in the same
/// way.
///
/// ```
/// use mbelib_rs::{AmbeParamExtractor, FrameKind};
///
/// let silence = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// let mut extractor = AmbeParamExtractor::new();
/// let parameters = extractor.extract(&silence);
/// assert_eq!(parameters.kind(), FrameKind::Voice);
/// let active = parameters.harmonics();
/// assert!(parameters.voiced()[..active].iter().all(|voiced| !voiced));
/// ```
#[derive(Debug, Clone)]
pub struct AmbeParamExtractor {
    history: History,
}

impl Default for AmbeParamExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbeParamExtractor {
    /// Makes an extractor for a new transmission.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            history: History::new(),
        }
    }

    /// Reads the next frame.
    pub fn extract(&mut self, ambe: &[u8; 9]) -> FrameParams {
        let frame = CorrectedFrame::read(ambe);
        let outcome = self.history.read(&frame);
        self.parameters(outcome, frame.total_errors)
    }

    /// Fills the place of a frame that did not arrive with the values of the
    /// frame before. The fourth such frame in a row clears the history.
    pub fn conceal(&mut self) -> FrameParams {
        let outcome = self.history.repeat(0);
        self.parameters(outcome, 0)
    }

    fn parameters(&mut self, outcome: Outcome, fec_errors: u32) -> FrameParams {
        let (kind, repeated) = match outcome {
            Outcome::Speech { repeated } => (FrameKind::Voice, repeated),
            Outcome::Lost => (FrameKind::Voice, true),
            Outcome::Erasure => (FrameKind::Erasure, false),
            Outcome::Tone { .. } => (FrameKind::Tone, false),
        };
        let mut out = FrameParams::empty(kind, fec_errors);
        out.repeated = repeated;
        if !matches!(outcome, Outcome::Speech { .. }) {
            self.history = History::new();
            return out;
        }
        let speech = &self.history.current;
        out.f0_hz = speech.w0 / std::f32::consts::TAU * 8000.0;
        out.harmonics = speech.l.min(PARAM_BANDS);
        for band in 1..=out.harmonics {
            if let (Some(v), Some(a)) = (
                out.voiced.get_mut(band - 1),
                out.amplitudes.get_mut(band - 1),
            ) {
                *v = speech.vl.get(band).copied().unwrap_or(false);
                *a = speech.ml.get(band).copied().unwrap_or(0.0);
            }
        }
        out
    }
}

/// Factor that makes 16-bit steps of the samples of the synthesizer.
const GAIN: f32 = 7.0;

/// The largest sample, 95 % of the full scale, as in mbelib-neo.
const CLAMP_MAX: f32 = 32_767.0 * 0.95;

/// Decodes the voice frames of one transmission.
///
/// A frame says how its gain and spectrum differ from the frame before. So make
/// one decoder for each transmission and give it the frames in their order. The
/// same frames always give the same samples.
#[derive(Debug, Clone)]
pub struct AmbeDecoder {
    /// The parameters of the frames, as they were read.
    history: History,
    /// The frame before, as it was played. It fades out in the next one.
    prev_enhanced: MbeParams,
    /// The state of the generator for the quiet noise.
    comfort_noise_state: u64,
    /// Where the sine of the last tone frame ended, in radians.
    tone_phase: f32,
    tuning: SynthesisTuning,
}

/// Checked coefficients for the sound of [`AmbeDecoder`].
///
/// They change how the decoder makes sound from the parameters of a frame, not
/// how it reads a frame. The default is [`Self::PARITY`].
///
/// ```
/// use mbelib_rs::{AmbeDecoder, SynthesisTuning, TuningSpec};
///
/// let tuning = SynthesisTuning::new(TuningSpec {
///     phase_jitter: 0.0,
///     ..TuningSpec::default()
/// })?;
/// let decoder = AmbeDecoder::with_tuning(tuning);
/// assert_eq!(decoder.tuning(), tuning);
/// # Ok::<(), mbelib_rs::TuningError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthesisTuning {
    enhance_alpha: f32,
    enhance_exponent: f32,
    enhance_clamp_lo: f32,
    enhance_clamp_hi: f32,
    unvoiced_gain: f32,
    phase_jitter: f32,
    envelope_postfilter: EnvelopePostfilter,
}

/// How the decoder sharpens the spectrum of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvelopePostfilter {
    /// As mbelib does.
    #[default]
    Reference,
    /// As mbelib does, then with the envelope weights of the TH-D75.
    #[cfg(feature = "kenwood-tables")]
    Kenwood,
}

/// Coefficients for [`SynthesisTuning::new`], which checks them.
///
/// The defaults are those of [`SynthesisTuning::PARITY`]. A coefficient must be
/// finite and not negative. Large values make the output clip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TuningSpec {
    /// Factor in the weight that each harmonic is multiplied with, which is
    /// greater for a strong one; 0.96 by default.
    pub enhance_alpha: f32,
    /// Exponent in that weight; 0.25 by default.
    pub enhance_exponent: f32,
    /// The least weight of a harmonic; 0.5 by default, at most
    /// [`Self::enhance_clamp_hi`].
    pub enhance_clamp_lo: f32,
    /// The greatest weight of a harmonic; 1.2 by default.
    pub enhance_clamp_hi: f32,
    /// Factor on the noise of unvoiced harmonics; 1.0 by default.
    pub unvoiced_gain: f32,
    /// Factor on the random phase of voiced harmonics; 1.0 by default. Zero
    /// turns it off.
    pub phase_jitter: f32,
}

impl Default for TuningSpec {
    fn default() -> Self {
        SynthesisTuning::PARITY.spec()
    }
}

/// A coefficient of [`TuningSpec`], named in a [`TuningError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuningParameter {
    /// [`TuningSpec::enhance_alpha`].
    EnhanceAlpha,
    /// [`TuningSpec::enhance_exponent`].
    EnhanceExponent,
    /// [`TuningSpec::enhance_clamp_lo`].
    EnhanceClampLo,
    /// [`TuningSpec::enhance_clamp_hi`].
    EnhanceClampHi,
    /// [`TuningSpec::unvoiced_gain`].
    UnvoicedGain,
    /// [`TuningSpec::phase_jitter`].
    PhaseJitter,
}

/// Coefficients that [`SynthesisTuning::new`] refuses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TuningError {
    /// A coefficient is negative, infinite or not a number.
    Coefficient {
        /// The coefficient.
        parameter: TuningParameter,
        /// Its value.
        value: f32,
    },
    /// The least weight of a harmonic is above the greatest.
    ClampOrder {
        /// The least weight.
        lower: f32,
        /// The greatest weight.
        upper: f32,
    },
}

impl std::fmt::Display for TuningError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Coefficient { parameter, value } => write!(
                formatter,
                "{parameter:?} coefficient {value} must be finite and nonnegative"
            ),
            Self::ClampOrder { lower, upper } => write!(
                formatter,
                "enhancement clamp {lower} exceeds upper weight {upper}"
            ),
        }
    }
}

impl std::error::Error for TuningError {}

impl SynthesisTuning {
    /// The coefficients of mbelib, which [`AmbeDecoder::new`] uses.
    pub const PARITY: Self = Self {
        enhance_alpha: 0.96,
        enhance_exponent: 0.25,
        enhance_clamp_lo: 0.5,
        enhance_clamp_hi: 1.2,
        unvoiced_gain: 1.0,
        phase_jitter: 1.0,
        envelope_postfilter: EnvelopePostfilter::Reference,
    };

    /// Checks the coefficients.
    ///
    /// # Errors
    ///
    /// Returns [`TuningError::Coefficient`] for a value that is negative,
    /// infinite or not a number, and [`TuningError::ClampOrder`] if the least
    /// weight is above the greatest.
    pub fn new(spec: TuningSpec) -> Result<Self, TuningError> {
        for (parameter, value) in [
            (TuningParameter::EnhanceAlpha, spec.enhance_alpha),
            (TuningParameter::EnhanceExponent, spec.enhance_exponent),
            (TuningParameter::EnhanceClampLo, spec.enhance_clamp_lo),
            (TuningParameter::EnhanceClampHi, spec.enhance_clamp_hi),
            (TuningParameter::UnvoicedGain, spec.unvoiced_gain),
            (TuningParameter::PhaseJitter, spec.phase_jitter),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(TuningError::Coefficient { parameter, value });
            }
        }
        if spec.enhance_clamp_lo > spec.enhance_clamp_hi {
            return Err(TuningError::ClampOrder {
                lower: spec.enhance_clamp_lo,
                upper: spec.enhance_clamp_hi,
            });
        }
        Ok(Self {
            enhance_alpha: spec.enhance_alpha,
            enhance_exponent: spec.enhance_exponent,
            enhance_clamp_lo: spec.enhance_clamp_lo,
            enhance_clamp_hi: spec.enhance_clamp_hi,
            unvoiced_gain: spec.unvoiced_gain,
            phase_jitter: spec.phase_jitter,
            envelope_postfilter: EnvelopePostfilter::Reference,
        })
    }

    /// The coefficients, to look at or to start other ones from.
    #[must_use]
    pub const fn spec(self) -> TuningSpec {
        TuningSpec {
            enhance_alpha: self.enhance_alpha,
            enhance_exponent: self.enhance_exponent,
            enhance_clamp_lo: self.enhance_clamp_lo,
            enhance_clamp_hi: self.enhance_clamp_hi,
            unvoiced_gain: self.unvoiced_gain,
            phase_jitter: self.phase_jitter,
        }
    }

    /// The same coefficients with another way to sharpen the spectrum.
    #[must_use]
    pub const fn with_envelope_postfilter(mut self, algorithm: EnvelopePostfilter) -> Self {
        self.envelope_postfilter = algorithm;
        self
    }

    /// How the decoder sharpens the spectrum.
    #[must_use]
    pub const fn envelope_postfilter(self) -> EnvelopePostfilter {
        self.envelope_postfilter
    }
}

impl Default for SynthesisTuning {
    fn default() -> Self {
        Self::PARITY
    }
}

impl AmbeDecoder {
    /// Makes a decoder for a new transmission. It decodes the first frame as if
    /// silence came before it.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_tuning(SynthesisTuning::PARITY)
    }

    /// Makes a decoder for a new transmission with other coefficients.
    ///
    /// They last until the decoder clears its history (see
    /// [`Self::decode_frame`]). Then the coefficients of
    /// [`SynthesisTuning::PARITY`] apply; the [`EnvelopePostfilter`] stays.
    #[must_use]
    pub const fn with_tuning(tuning: SynthesisTuning) -> Self {
        Self {
            history: History::new(),
            prev_enhanced: MbeParams::new(),
            comfort_noise_state: adaptive::COMFORT_NOISE_INIT_SEED,
            tone_phase: 0.0,
            tuning,
        }
    }

    /// The coefficients that the next frame is decoded with.
    #[must_use]
    pub const fn tuning(&self) -> SynthesisTuning {
        self.tuning
    }

    const fn reset_history(&mut self) {
        *self = Self::with_tuning(
            SynthesisTuning::PARITY.with_envelope_postfilter(self.tuning.envelope_postfilter()),
        );
    }

    /// Decodes the next frame to 160 samples at 8 kHz, which is 20 ms.
    ///
    /// Every nine bytes are a valid input:
    ///
    /// | Frame | Sound |
    /// |---|---|
    /// | voice, at most three bits corrected | the speech of the frame |
    /// | voice, more bits corrected | the speech of the frame before |
    /// | the third such frame in a row and later ones | quiet noise or silence |
    /// | tone | a sine wave |
    /// | tone without a known pitch, or erasure | silence |
    ///
    /// A tone, an erasure and the fourth damaged frame in a row clear the
    /// history: the next frame is decoded as the first one of a transmission.
    /// Samples stay within 95 % of full scale.
    #[must_use]
    pub fn decode_frame(&mut self, ambe: &[u8; 9]) -> [i16; FRAME_SAMPLES] {
        let outcome = self.history.read(&CorrectedFrame::read(ambe));
        self.sound(outcome)
    }

    /// Makes the sound for a frame that did not arrive, for example after a gap
    /// in the sequence numbers of a network stream.
    ///
    /// Call it once for each missing frame, in its place between the frames that
    /// did arrive. It repeats the speech of the frame before; from the third
    /// missing or damaged frame in a row on it gives quiet noise or silence. The
    /// fourth clears the history.
    #[must_use]
    pub fn conceal_frame(&mut self) -> [i16; FRAME_SAMPLES] {
        let outcome = self.history.repeat(0);
        self.sound(outcome)
    }

    fn sound(&mut self, outcome: Outcome) -> [i16; FRAME_SAMPLES] {
        match outcome {
            Outcome::Speech { .. } => self.synthesize_current(),
            // mbelib reads tones and plays silence. A DVSI encoder sends them for
            // every pure tone, so they are played here.
            Outcome::Tone { index, volume } if (5..=122).contains(&index) => {
                self.synthesize_tone(index, volume)
            }
            Outcome::Tone { .. } | Outcome::Erasure => {
                self.reset_history();
                [0_i16; FRAME_SAMPLES]
            }
            Outcome::Lost => {
                let mut pcm_f = [0.0_f32; FRAME_SAMPLES];
                adaptive::synthesize_comfort_noise(&mut pcm_f, &mut self.comfort_noise_state);
                let noise_state = self.comfort_noise_state;
                self.reset_history();
                self.comfort_noise_state = noise_state;
                float_to_i16(&pcm_f)
            }
        }
    }

    /// Makes a sine of `index × 31.25 Hz` that goes on where the last tone frame
    /// ended, and clears the history.
    ///
    /// Its amplitude `volume × 32` is an estimate: a TH-D75 with a loud test tone
    /// sends a volume from 168 to 184, which then is as loud as speech.
    fn synthesize_tone(&mut self, index: u8, volume: u8) -> [i16; FRAME_SAMPLES] {
        let step = core::f32::consts::TAU * f32::from(index) * 31.25 / 8000.0;
        let amp = f32::from(volume) * 32.0;
        let mut pcm = [0_i16; FRAME_SAMPLES];
        for slot in &mut pcm {
            self.tone_phase = (self.tone_phase + step) % core::f32::consts::TAU;
            #[expect(clippy::cast_possible_truncation, reason = "at most 255 * 32")]
            {
                *slot = (self.tone_phase.sin() * amp) as i16;
            }
        }
        let phase = self.tone_phase;
        let noise_state = self.comfort_noise_state;
        self.reset_history();
        self.tone_phase = phase;
        self.comfort_noise_state = noise_state;
        pcm
    }

    /// Makes the sound of [`History::current`].
    fn synthesize_current(&mut self) -> [i16; FRAME_SAMPLES] {
        let cur = &mut self.history.current;

        // The energy before the spectrum is sharpened.
        let pre_enhance_rm0 = (1..=cur.l)
            .map(|l| {
                let m = cur.ml.get(l).copied().unwrap_or(0.0);
                m * m
            })
            .sum::<f32>();

        enhance::spectral_amp_enhance(cur, &self.tuning);

        adaptive::apply_adaptive_smoothing(cur, &self.prev_enhanced, Some(pre_enhance_rm0));

        let muted = adaptive::requires_muting(cur);

        let mut pcm_f = [0.0_f32; FRAME_SAMPLES];
        if muted {
            adaptive::synthesize_comfort_noise(&mut pcm_f, &mut self.comfort_noise_state);
        } else {
            synthesize::synthesize_speech(&mut pcm_f, cur, &mut self.prev_enhanced, &self.tuning);
        }

        self.prev_enhanced.clone_from(cur);

        float_to_i16(&pcm_f)
    }
}

impl Default for AmbeDecoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Turns the samples of the synthesizer into 16-bit integers.
///
/// The synthesizer has a scale of its own; samples from -1 to 1 go through
/// [`sample_to_i16`]. This rounds to the nearest integer, while mbelib cuts the
/// fraction off.
fn float_to_i16(input: &[f32; FRAME_SAMPLES]) -> [i16; FRAME_SAMPLES] {
    let mut output = [0_i16; FRAME_SAMPLES];

    let gain_v = f32x4::splat(GAIN);
    let max_v = f32x4::splat(CLAMP_MAX);
    let min_v = f32x4::splat(-CLAMP_MAX);

    let mut i = 0;
    while i + 4 <= FRAME_SAMPLES {
        let chunk = f32x4::from([
            input.get(i).copied().unwrap_or(0.0),
            input.get(i + 1).copied().unwrap_or(0.0),
            input.get(i + 2).copied().unwrap_or(0.0),
            input.get(i + 3).copied().unwrap_or(0.0),
        ]);
        let scaled = chunk * gain_v;
        let clamped = scaled.fast_min(max_v).fast_max(min_v);
        let rounded: i32x4 = clamped.round_int();
        let arr: [i32; 4] = rounded.into();
        for (j, &v) in arr.iter().enumerate() {
            #[expect(clippy::cast_possible_truncation, reason = "at most 31129")]
            if let Some(slot) = output.get_mut(i + j) {
                *slot = v as i16;
            }
        }
        i += 4;
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_to_i16_matches_scalar() {
        let mut input = [0.0_f32; FRAME_SAMPLES];
        for (i, slot) in input.iter_mut().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a number below 160 is exact in f32"
            )]
            {
                *slot = ((i as f32 / 80.0) - 1.0) * 5000.0;
            }
        }

        let simd_out = float_to_i16(&input);

        for (n, (&got, &inp)) in simd_out.iter().zip(input.iter()).enumerate() {
            let expected = (inp * GAIN).clamp(-CLAMP_MAX, CLAMP_MAX).round();
            #[expect(clippy::cast_possible_truncation, reason = "at most 31129")]
            let expected_i16 = expected as i16;
            let diff = (i32::from(got) - i32::from(expected_i16)).abs();
            assert!(
                diff <= 1,
                "sample {n}: got {got}, expected {expected_i16} (input={inp})"
            );
        }
    }

    #[test]
    fn float_to_i16_clamps_extremes() {
        let mut input = [0.0_f32; FRAME_SAMPLES];
        input[0] = 1_000_000.0;
        input[1] = -1_000_000.0;
        input[2] = 0.0;
        input[3] = -0.0;

        let out = float_to_i16(&input);
        assert_eq!(out[..4], [31_129, -31_129, 0, 0]);
    }

    #[test]
    fn the_noise_after_two_losses_differs() {
        let mut decoder = AmbeDecoder::new();
        let mut loss = || {
            let _voice = decoder.decode_frame(&[0; 9]);
            [(); 4].map(|()| decoder.conceal_frame())
        };
        let ([.., first], [.., second]) = (loss(), loss());
        assert_ne!(first, second, "the noise goes on where it stopped");
    }
}

#[cfg(test)]
mod param_extractor_tests {
    use super::*;

    const SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

    #[test]
    fn silence_frame_yields_valid_voice_params() {
        let mut ex = AmbeParamExtractor::new();
        let p = ex.extract(&SILENCE);
        assert_eq!(p.kind, FrameKind::Voice);
        assert!(!p.repeated);
        assert_eq!(p.fec_errors, 0);
        assert!(
            (9..=PARAM_BANDS).contains(&p.harmonics),
            "harmonics {} out of codec range",
            p.harmonics
        );
        assert!(
            p.f0_hz > 0.0 && p.f0_hz < 500.0,
            "f0 {} implausible",
            p.f0_hz
        );
        for i in p.harmonics..PARAM_BANDS {
            assert_eq!(p.voiced.get(i), Some(&false));
            assert_eq!(p.amplitudes.get(i), Some(&0.0));
        }
    }

    #[test]
    fn extraction_is_deterministic_per_stream() {
        let mut a = AmbeParamExtractor::new();
        let mut b = AmbeParamExtractor::new();
        for _ in 0..3 {
            assert_eq!(a.extract(&SILENCE), b.extract(&SILENCE));
        }
    }

    #[test]
    fn conceal_repeats_previous_parameters() {
        let mut ex = AmbeParamExtractor::new();
        let voice = ex.extract(&SILENCE);
        let gap = ex.conceal();
        assert!(gap.repeated);
        assert_eq!(gap.kind, FrameKind::Voice);
        assert!((gap.f0_hz - voice.f0_hz).abs() < f32::EPSILON);
        assert_eq!(gap.harmonics, voice.harmonics);
    }

    #[test]
    fn sustained_concealment_resets_like_the_decoder() {
        let mut ex = AmbeParamExtractor::new();
        let _voice = ex.extract(&SILENCE);
        for _ in 0..3 {
            let p = ex.conceal();
            assert!(p.repeated);
            assert!(p.harmonics > 0, "repeats keep the model alive");
        }
        let reset = ex.conceal();
        assert!(reset.repeated);
        assert_eq!(reset.harmonics, 0, "sustained loss resets the model");
    }

    #[test]
    fn kind_and_errors_agree_with_frame_fec() {
        /// A 437.5 Hz tone with one damaged bit.
        const TONE: [u8; 9] = [0xD0, 0x4B, 0x28, 0xB2, 0x57, 0x44, 0xE4, 0x08, 0x1C];
        let tone = frame_fec(&TONE);
        assert_eq!((tone.kind, tone.total_errors), (FrameKind::Tone, 1), "tone");
        for frame in [[0u8; 9], SILENCE, [0xFF; 9], [0xA5; 9], TONE] {
            let parameters = AmbeParamExtractor::new().extract(&frame);
            let fec = frame_fec(&frame);
            assert_eq!(
                (parameters.kind, parameters.fec_errors),
                (fec.kind, fec.total_errors),
                "{frame:02X?}"
            );
        }
    }

    #[test]
    fn pitch_agrees_with_the_trace() {
        let frame = [0; 9];
        let parameters = AmbeParamExtractor::new().extract(&frame);
        let trace = decode_trace(&frame);
        let f0_hz = trace.angular_frequency_rad / std::f32::consts::TAU * 8000.0;
        assert!((f0_hz - parameters.f0_hz).abs() < 0.01, "{f0_hz} Hz");
        assert_eq!(trace.harmonics, parameters.harmonics, "harmonics");
    }
}

#[cfg(test)]
mod frame_fec_tests {
    use super::*;

    /// The frame for silence (`MMDVMHost/DStarDefines.h:44`).
    const SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

    /// The frame for silence with these bits wrong, counted from 0 in the order in
    /// which they are sent.
    fn silence_with_wrong(bits: &[usize]) -> [u8; 9] {
        let mut frame = SILENCE;
        for &bit in bits {
            if let Some(byte) = frame.get_mut(bit / 8) {
                *byte ^= 1 << (bit % 8);
            }
        }
        frame
    }

    /// The bits of a frame that count as one error in C0 or in C1 if they are
    /// wrong.
    fn protected_bits() -> [Vec<usize>; 2] {
        [1, 0].map(|c0_errors| {
            (0..72)
                .filter(|&bit| {
                    let fec = frame_fec(&silence_with_wrong(&[bit]));
                    (fec.c0_errors, fec.total_errors) == (c0_errors, 1)
                })
                .collect()
        })
    }

    #[test]
    fn silence_frame_is_clean() {
        let fec = frame_fec(&SILENCE);
        assert_eq!(fec.total_errors, 0);
        assert_eq!(fec.kind, FrameKind::Voice);
    }

    /// Zeros are a codeword for C0, but not for C1, which is sent with a random
    /// sequence added.
    #[test]
    fn a_frame_of_zeros_has_two_errors() {
        let fec = frame_fec(&[0; 9]);
        assert_eq!((fec.c0_errors, fec.total_errors), (0, 2));
        assert_eq!(fec.kind, FrameKind::Voice);
    }

    #[test]
    fn only_the_data_bits_of_a_codeword_count() {
        let [c0, c1] = protected_bits();
        assert_eq!((c0.len(), c1.len()), (12, 12), "C0 {c0:?}, C1 {c1:?}");
    }

    #[test]
    fn a_frame_with_four_corrected_bits_is_not_used() -> Result<(), Box<dyn std::error::Error>> {
        let [c0, c1] = protected_bits();
        let ([a, b, ..], [c, d, ..]) = (c0.as_slice(), c1.as_slice()) else {
            return Err("two bits of each codeword".into());
        };

        let mut extractor = AmbeParamExtractor::new();
        let clean = extractor.extract(&SILENCE);
        assert!(!clean.repeated, "a clean frame");

        let three = extractor.extract(&silence_with_wrong(&[*a, *b, *c]));
        assert_eq!((three.fec_errors, three.repeated), (3, false));
        assert_eq!(three.harmonics, clean.harmonics, "all three are corrected");

        let four = extractor.extract(&silence_with_wrong(&[*a, *b, *c, *d]));
        assert_eq!((four.fec_errors, four.repeated), (4, true));
        assert_eq!(four.kind, FrameKind::Voice);
        assert_eq!(four.harmonics, three.harmonics, "those of the frame before");
        Ok(())
    }

    #[test]
    fn kind_agrees_with_decode_trace_b0() {
        for frame in [[0u8; 9], SILENCE, [0xFF; 9], [0xA5; 9]] {
            let b = decode_trace(&frame).parameters();
            assert_eq!(
                frame_fec(&frame).kind,
                decode::frame_kind(b[0]),
                "frame {frame:02X?}"
            );
        }
    }

    #[test]
    fn pitch_codes_from_120_on_are_special() {
        let kinds: Vec<FrameKind> = (118..128).map(decode::frame_kind).collect();
        let [voice, erasure, tone] = [FrameKind::Voice, FrameKind::Erasure, FrameKind::Tone];
        assert_eq!(
            kinds,
            [
                voice, voice, erasure, erasure, erasure, erasure, voice, voice, tone, tone
            ],
            "124 and 125 are silence, decoded as voice"
        );
        assert_eq!(decode::pitch(119).1, 56, "the lowest voice");
        assert_eq!([124, 125].map(decode::pitch), [(1.0 / 32.0, 14); 2]);
    }
}
