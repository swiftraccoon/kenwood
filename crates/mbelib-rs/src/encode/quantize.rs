// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Turns the pitch, the voicing and the amplitudes of a frame into its 49 data
//! bits, after `ambe_encoder.cc` in OP25.
//!
//! The bits hold nine indices into the tables of [`crate::tables`]:
//!
//! - `b0`, the pitch: see [`crate::encode::pitch_quant`]. 124 stands for
//!   silence.
//! - `b1`, the voicing: the row of the table that is wrong for the least power
//!   (`ambe_encoder.cc:200-227`).
//! - `b2`, the gain: the mean of the logarithms of the amplitudes, less 7.5.
//! - `b3` to `b8`, the shape of the spectrum. The harmonics are cut into four
//!   blocks, and each block goes through a cosine transform. The first two
//!   coefficients of all blocks go through a second one and give `b3` and `b4`;
//!   the next four of each block give `b5` to `b8`.
//!
//! A frame says only how its spectrum differs from 0.65 times that of the frame
//! before, as the decoder has it. So the encoder decodes its own bits and keeps
//! the result, as OP25 does (`ambe_encoder.cc:486`).
//!
//! The example `validate_quantize_vs_op25` compares each index with OP25.

use crate::ecc::AMBE_DATA_BITS;
use crate::encode::pitch::PitchEstimate;
use crate::encode::spectral::SpectralAmplitudes;
use crate::encode::stage::{StageError, StageField};
use crate::encode::vuv::VuvDecisions;
use crate::{frame, tables};

/// Coefficients behind `b3` and `b4`, with the first, which is the mean.
const PRBA_BLOCKS: usize = 8;
/// Blocks of harmonics.
const IDCT_BLOCKS: usize = 4;
/// Coefficients of a block that have a place in the frame.
const MAX_HOC_TERMS: usize = 6;

/// What a decoder has after a frame: the amplitudes, their number and the gain.
///
/// The next frame says only how its spectrum differs from this one, so its
/// encoder has to know it. It is [`Self::ZERO`] before the first frame and
/// [`QuantizeOutcome::previous_state`] after that.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrevFrameState {
    /// The binary logarithms, by the number of the harmonic. Entry 0 is not used.
    pub(crate) log2_ml: [f32; 57],
    /// The number of harmonics.
    pub(crate) l: usize,
    /// The gain. The encoder only carries it on: like OP25, it does not subtract it
    /// from the gain of the next frame.
    pub(crate) prev_gamma: f32,
}

impl PrevFrameState {
    /// The state before the first frame.
    pub const ZERO: Self = Self {
        log2_ml: [0.0; 57],
        l: 0,
        prev_gamma: 0.0,
    };
    /// Makes the state from what a decoder has after the frame before, for example
    /// from the trace of another encoder.
    ///
    /// `log2_ml` is as [`Self::log2_ml`] returns it. Entries above `harmonics` are
    /// not used.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Count`] for more than 56 harmonics and
    /// [`StageError::Value`] for a number that is infinite or not a number.
    pub fn new(
        log2_ml: [f32; 57],
        harmonics: usize,
        previous_gain: f32,
    ) -> Result<Self, StageError> {
        if harmonics > 56 {
            return Err(StageError::Count {
                field: StageField::PreviousMagnitudes,
                actual: harmonics,
                maximum: 56,
            });
        }
        for (index, &value) in log2_ml.iter().enumerate() {
            if !value.is_finite() {
                return Err(StageError::Value {
                    field: StageField::PreviousMagnitudes,
                    index,
                    value,
                });
            }
        }
        if !previous_gain.is_finite() {
            return Err(StageError::Value {
                field: StageField::PreviousGain,
                index: 0,
                value: previous_gain,
            });
        }
        Ok(Self {
            log2_ml,
            l: harmonics,
            prev_gamma: previous_gain,
        })
    }
    /// The binary logarithm of each amplitude, less a number that is the same for
    /// all. Harmonic `n` is entry `n`, and entry 0 is not used.
    #[must_use]
    pub const fn log2_ml(&self) -> &[f32; 57] {
        &self.log2_ml
    }
    /// How many harmonics the frame had.
    #[must_use]
    pub const fn harmonics(self) -> usize {
        self.l
    }
    /// The gain of the frame, a binary logarithm.
    #[must_use]
    pub const fn previous_gain(self) -> f32 {
        self.prev_gamma
    }
}

impl Default for PrevFrameState {
    fn default() -> Self {
        Self::ZERO
    }
}

/// The data bits of a frame, and what the next frame needs from it. Made by
/// [`quantize`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuantizeOutcome {
    pub(crate) ambe_d: [u8; AMBE_DATA_BITS],
    pub(crate) prev_log2_ml: [f32; 57],
    pub(crate) prev_l: usize,
    pub(crate) prev_gamma: f32,
}

impl QuantizeOutcome {
    /// The 49 data bits without error correction, one byte (0 or 1) each.
    #[must_use]
    pub const fn data_bits(self) -> [u8; AMBE_DATA_BITS] {
        self.ambe_d
    }
    /// The nine codebook indices `b0` to `b8` in the data bits.
    #[must_use]
    pub fn parameters(self) -> [usize; 9] {
        frame::parameters(&self.ambe_d)
    }

    /// The state for the next frame.
    #[must_use]
    pub const fn previous_state(self) -> PrevFrameState {
        PrevFrameState {
            log2_ml: self.prev_log2_ml,
            l: self.prev_l,
            prev_gamma: self.prev_gamma,
        }
    }
}

/// Chooses the codebook entries that come closest to a frame.
///
/// `prev` is [`QuantizeOutcome::previous_state`] of the frame before, and
/// [`PrevFrameState::ZERO`] for the first one.
///
/// # Errors
///
/// Returns [`StageError::BandCount`] if `vuv` and `amps` do not belong to the
/// same number of harmonics, and another [`StageError`] if the amplitudes are
/// too large to compute with.
pub fn quantize(
    pitch: PitchEstimate,
    vuv: VuvDecisions,
    amps: &SpectralAmplitudes,
    prev: &PrevFrameState,
) -> Result<QuantizeOutcome, StageError> {
    let expected = if amps.num_harmonics <= 36 {
        amps.num_harmonics.div_ceil(3)
    } else {
        12
    };
    if vuv.num_bands != expected {
        return Err(StageError::BandCount {
            harmonics: amps.num_harmonics,
            expected,
            actual: vuv.num_bands,
        });
    }
    let output = quantize_kernel(pitch, vuv, amps, prev);
    let _state = PrevFrameState::new(output.prev_log2_ml, output.prev_l, output.prev_gamma)?;
    Ok(output)
}

pub(crate) fn quantize_kernel(
    pitch: PitchEstimate,
    vuv: VuvDecisions,
    amps: &SpectralAmplitudes,
    prev: &PrevFrameState,
) -> QuantizeOutcome {
    let b0 = quantize_pitch(pitch, amps.num_harmonics);

    let b1 = quantize_vuv(&pitch, &vuv, amps);

    let (b2, reconstructed_gamma) = quantize_gain(&pitch, &vuv, amps, prev.prev_gamma);

    let lsa = compute_lsa(b0, &vuv, amps);
    let mut t_residuals = compute_spectral_residuals(&lsa, amps.num_harmonics, prev);
    // The gain says how loud the frame is, so the mean of the differences goes.
    if amps.num_harmonics > 0 {
        let mut mean_t = 0.0_f32;
        for &v in t_residuals.iter().take(amps.num_harmonics) {
            mean_t += v;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "at most 56 harmonics are exact in f32"
        )]
        let n_f = amps.num_harmonics as f32;
        mean_t /= n_f;
        for slot in t_residuals.iter_mut().take(amps.num_harmonics) {
            *slot -= mean_t;
        }
    }
    let spectrum = quantize_spectrum(&t_residuals, amps.num_harmonics);
    let QuantizedSpectrum {
        b3,
        b4,
        b5,
        b6,
        b7,
        b8,
    } = spectrum;

    let ambe_d = frame::data_bits([
        b0.into(),
        b1.into(),
        b2.into(),
        b3.into(),
        b4.into(),
        b5.into(),
        b6.into(),
        b7.into(),
        b8.into(),
    ]);

    // Decode the bits as the receiver will. The gain of the frame before is left
    // out, so that all logarithms are too low by half of it; the next frame does
    // not see that, since it takes their mean away.
    let mut cur_reconstructed = crate::params::MbeParams::new();
    let decoder_prev_params = {
        let mut p = crate::params::MbeParams::new();
        p.log2_ml = prev.log2_ml;
        p.l = prev.l;
        p
    };
    let _status =
        crate::decode::decode_params(&ambe_d, &mut cur_reconstructed, &decoder_prev_params);

    QuantizeOutcome {
        ambe_d,
        prev_log2_ml: cur_reconstructed.log2_ml,
        prev_l: cur_reconstructed.l,
        prev_gamma: reconstructed_gamma,
    }
}

/// The binary logarithms of the amplitudes, as the decoder has to get them,
/// with an addition for voiced and one for unvoiced harmonics
/// (`ambe_encoder.cc:229-248`).
fn compute_lsa(b0: u8, vuv: &VuvDecisions, amps: &SpectralAmplitudes) -> [f32; 57] {
    let mut lsa = [0.0_f32; 57];
    if amps.num_harmonics == 0 {
        return lsa;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 56 harmonics are exact in f32"
    )]
    let num_harms_f = amps.num_harmonics as f32;
    let log_l_2 = 0.5 * num_harms_f.log2();
    // The pitch that the frame says, not the measured one (`ambe_encoder.cc:234`).
    let f0 = *tables::W0_TABLE.get(b0 as usize).unwrap_or(&0.0);
    let log_l_w0 = 0.5_f32.mul_add(
        (num_harms_f * f0 * 2.0 * std::f32::consts::PI).log2(),
        2.289,
    );
    for i in 0..amps.num_harmonics {
        let sa = amps.magnitudes.get(i).copied().unwrap_or(0.0);
        let sa_scaled = (sa * SA_SCALE).max(1.0);
        // A band has three harmonics, and the last band the rest.
        let band = (i / 3).min(vuv.num_bands.saturating_sub(1));
        let voiced = vuv.voiced.get(band).copied().unwrap_or(false);
        let offset = if voiced { log_l_2 } else { log_l_w0 };
        let lsa_i = offset + sa_scaled.log2();
        if let Some(slot) = lsa.get_mut(i) {
            *slot = lsa_i;
        }
    }
    lsa
}

/// What each of the `n` logarithms has more than 0.65 times the frame before
/// predicts.
///
/// The frame before can have another number of harmonics, so its amplitudes are
/// interpolated. The mean of the prediction is added again, because the decoder
/// takes it away, too.
fn compute_spectral_residuals(lsa: &[f32; 57], n: usize, prev: &PrevFrameState) -> [f32; 57] {
    let mut t = [0.0_f32; 57];
    if n == 0 {
        return t;
    }
    // The first amplitude also stands for the frequencies below it
    // (`ambe_encoder.cc:277`).
    let mut prev_log2_ml = prev.log2_ml;
    prev_log2_ml[0] = prev_log2_ml[1];
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 56 harmonics are exact in f32"
    )]
    let l_prev_l = if n == 0 {
        0.0
    } else {
        prev.l as f32 / n as f32
    };

    let mut interp_prev = [0.0_f32; 57];
    let mut sum_interp = 0.0_f32;
    for (idx, slot) in interp_prev.iter_mut().enumerate().take(n) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "at most 56 harmonics are exact in f32"
        )]
        let kl = l_prev_l * (idx + 1) as f32;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounds down a number from 0 to 56"
        )]
        let kl_floor = kl as usize;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 56 is exact in f32"
        )]
        let kl_frac = kl - kl_floor as f32;
        let p0 = *prev_log2_ml.get(kl_floor.min(56)).unwrap_or(&0.0);
        let p1 = *prev_log2_ml.get((kl_floor + 1).min(56)).unwrap_or(&0.0);
        let interp = (1.0 - kl_frac).mul_add(p0, kl_frac * p1);
        *slot = interp;
        sum_interp += interp;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 56 harmonics are exact in f32"
    )]
    let n_f = n as f32;
    let sum43 = (0.65_f32 / n_f) * sum_interp;
    for (idx, slot) in t.iter_mut().enumerate().take(n) {
        let lsa_i = lsa.get(idx).copied().unwrap_or(0.0);
        let prediction = 0.65_f32 * interp_prev.get(idx).copied().unwrap_or(0.0);
        *slot = lsa_i - prediction + sum43;
    }
    t
}

/// The pitch index for a number of harmonics, or 124 for silence if the
/// confidence is below 0.05.
fn quantize_pitch(pitch: PitchEstimate, target_l: usize) -> u8 {
    if pitch.confidence < 0.05 {
        return 124;
    }
    // In steps of 1/256 sample. OP25 takes periods from 19.875 to 123.125 samples
    // (`ambe_encoder.cc:163`).
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number that is not negative; one above the range of u32 becomes \
                  the largest one, and the table ends long before"
    )]
    let ref_pitch_q8_8 = (pitch.period_samples * 256.0).round().max(0.0) as u32;
    crate::encode::pitch_quant::pitch_index(ref_pitch_q8_8, target_l, &tables::L_TABLE)
}

/// Chooses the row of [`tables::VUV_TABLE`] that is wrong for the least power
/// (`ambe_encoder.cc:200-227`).
///
/// A row has eight entries of 500 Hz each. A strong harmonic with the wrong
/// voicing is heard, a weak one is not. The bands are spread evenly over the
/// harmonics here, not three to a band as in [`compute_lsa`].
fn quantize_vuv(pitch: &PitchEstimate, vuv: &VuvDecisions, amps: &SpectralAmplitudes) -> u8 {
    if amps.num_harmonics == 0 {
        return 0;
    }
    let w0 = pitch.f0_hz / 8000.0;
    let mut best_idx: u8 = 0;
    let mut best_en = f32::INFINITY;
    for (idx, row) in tables::VUV_TABLE.iter().enumerate() {
        let mut en = 0.0_f32;
        for l in 1..=amps.num_harmonics {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "rounds down a number from 0 to 448"
            )]
            let jl = ((l as f32) * 16.0 * w0) as usize;
            let row_slot = row.get(jl.min(7)).copied().unwrap_or(0) == 1;
            let band = ((l - 1) * vuv.num_bands / amps.num_harmonics).min(vuv.num_bands - 1);
            let obs = vuv.voiced.get(band).copied().unwrap_or(false);
            if obs != row_slot {
                let m = amps.magnitudes.get(l - 1).copied().unwrap_or(0.0);
                let harmonic_energy = m * m;
                en += harmonic_energy;
            }
        }
        if en < best_en {
            best_en = en;
            #[expect(clippy::cast_possible_truncation, reason = "the table has 16 rows")]
            {
                best_idx = idx as u8;
            }
        }
    }
    best_idx
}

/// Factor for the amplitudes in front of the logarithm. They already have the
/// scale of the 16-bit numbers in OP25 (`ambe_encoder.cc:241-248`).
const SA_SCALE: f32 = 1.0;

/// What is subtracted from the gain before `b2` is chosen, 7.5 for D-STAR
/// (`ambe_encoder.cc:256`, `dv_tx.py:49-53`).
///
/// Do not lower it to please a test. With 3.0 and with 0.0, sine waves and the
/// captures of a TH-D75 come out better, but a real voice clips all the time.
/// The harmonics that a clean test signal does not have count as an amplitude
/// of 1. A microphone gives them 5 to 50, because a room is never silent, and
/// the mean is higher. Change this number only after listening to a voice that
/// was recorded with a microphone.
const D_STAR_GAIN_ADJUST: f32 = 7.5;

/// Chooses `b2` (`ambe_encoder.cc:248-263`), and returns the gain that the
/// decoder will have as the second value.
///
/// The decoder adds half of the gain of the frame before to what `b2` says.
/// OP25 subtracts it here for DMR and YSF, but not for D-STAR. So the gain of a
/// steady voice comes out twice as high as `b2` says, and differences in
/// loudness double: 5 dB become 10 dB.
fn quantize_gain(
    pitch: &PitchEstimate,
    vuv: &VuvDecisions,
    amps: &SpectralAmplitudes,
    prev_gamma: f32,
) -> (u8, f32) {
    if amps.num_harmonics == 0 {
        return (0, 0.5 * prev_gamma);
    }
    let gain = compute_gain_from_amps(pitch, vuv, amps);
    let diff_gain = gain - D_STAR_GAIN_ADJUST;

    let mut best_idx: u8 = 0;
    let mut best_err = f32::INFINITY;
    for (idx, &v) in tables::DG_TABLE.iter().enumerate() {
        let err = (v - diff_gain).abs();
        if err < best_err {
            best_err = err;
            #[expect(clippy::cast_possible_truncation, reason = "the table has 64 entries")]
            {
                best_idx = idx as u8;
            }
        }
    }
    let chosen_delta = *tables::DG_TABLE.get(best_idx as usize).unwrap_or(&0.0);
    let reconstructed_gamma = 0.5_f32.mul_add(prev_gamma, chosen_delta);
    (best_idx, reconstructed_gamma)
}

/// The gain of a frame: the mean of the logarithms as in [`compute_lsa`], but
/// from the measured pitch, and harmonic `i` takes the voicing of band `i`. So
/// harmonics after the twelfth count as unvoiced.
fn compute_gain_from_amps(
    pitch: &PitchEstimate,
    vuv: &VuvDecisions,
    amps: &SpectralAmplitudes,
) -> f32 {
    if amps.num_harmonics == 0 {
        return 0.0;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 56 harmonics are exact in f32"
    )]
    let num_harms_f = amps.num_harmonics as f32;
    let log_l_2 = 0.5 * num_harms_f.log2();
    let w0 = pitch.f0_hz / 8000.0;
    let log_l_w0 = 0.5_f32.mul_add(
        (num_harms_f * w0 * 2.0 * std::f32::consts::PI).log2(),
        2.289,
    );

    let mut lsa_sum = 0.0_f32;
    for i in 0..amps.num_harmonics {
        let sa = amps.magnitudes.get(i).copied().unwrap_or(0.0);
        let sa_scaled = (sa * SA_SCALE).max(1.0);
        let voiced = vuv.voiced.get(i).copied().unwrap_or(false);
        let offset = if voiced { log_l_2 } else { log_l_w0 };
        lsa_sum += offset + sa_scaled.log2();
    }
    lsa_sum / num_harms_f
}

/// The indices for the shape of the spectrum.
struct QuantizedSpectrum {
    /// Row of [`tables::PRBA24_TABLE`], nine bits.
    b3: u16,
    /// Row of [`tables::PRBA58_TABLE`], seven bits.
    b4: u8,
    /// Row of [`tables::HOC_B5_TABLE`] for the first block, four bits.
    b5: u8,
    /// Row of [`tables::HOC_B6_TABLE`] for the second block, four bits.
    b6: u8,
    /// Row of [`tables::HOC_B7_TABLE`] for the third block, four bits.
    b7: u8,
    /// Row of [`tables::HOC_B8_TABLE`] for the fourth block, an even number of four
    /// bits.
    b8: u8,
}

/// Chooses `b3` to `b8` for the differences of `n` harmonics.
#[expect(
    clippy::cast_precision_loss,
    reason = "a block has at most 17 harmonics"
)]
#[expect(
    clippy::too_many_lines,
    reason = "one step after the other, in the order of ambe_encoder.cc"
)]
fn quantize_spectrum(t_residuals: &[f32; 57], n: usize) -> QuantizedSpectrum {
    let zero = QuantizedSpectrum {
        b3: 0,
        b4: 0,
        b5: 0,
        b6: 0,
        b7: 0,
        b8: 0,
    };
    if n == 0 {
        return zero;
    }

    let mut log_m = [0.0_f32; 56];
    for (slot, &v) in log_m.iter_mut().zip(t_residuals.iter().take(n)) {
        *slot = v;
    }

    let ji = lookup_ji(n);

    // The cosine transform of each block. Entry `[block][k]` is coefficient `k`,
    // both counted from 1.
    let mut cik = [[0.0_f32; MAX_HOC_TERMS + 1]; IDCT_BLOCKS + 1];
    let mut base: usize = 0;
    for blk in 1..=IDCT_BLOCKS {
        let ji_val = *ji.get(blk).unwrap_or(&0);
        if ji_val == 0 {
            continue;
        }
        let block_end = (base + ji_val).min(n);
        let block_len = block_end.saturating_sub(base);
        if block_len == 0 {
            continue;
        }
        let Some(block) = log_m.get(base..block_end) else {
            continue;
        };
        for k in 1..=ji_val.min(MAX_HOC_TERMS) {
            let mut sum = 0.0_f32;
            let step = std::f32::consts::PI * (k as f32 - 1.0) / ji_val as f32;
            for (j, &m) in block.iter().enumerate() {
                let angle = step * (j as f32 + 0.5);
                let dct_component = m * angle.cos();
                sum += dct_component;
            }
            // The decoder doubles all but the first coefficient, so all are divided by the
            // length of the block here.
            if let Some(block) = cik.get_mut(blk)
                && let Some(slot) = block.get_mut(k)
            {
                *slot = sum / ji_val as f32;
            }
        }
        base = block_end;
    }

    // The decoder takes the first two coefficients of a block from the sum and the
    // difference of two values, `0.5 * (odd + even)` and
    // `(odd - even) / (2 * sqrt(2))`. This is the reverse.
    let sqrt2 = std::f32::consts::SQRT_2;
    let mut ri = [0.0_f32; PRBA_BLOCKS + 1];
    for blk in 1..=IDCT_BLOCKS {
        let c1 = *cik.get(blk).and_then(|b| b.get(1)).unwrap_or(&0.0);
        let c2 = *cik.get(blk).and_then(|b| b.get(2)).unwrap_or(&0.0);
        let r_odd = sqrt2.mul_add(c2, c1);
        let r_even = sqrt2.mul_add(-c2, c1);
        if let Some(slot) = ri.get_mut(2 * blk - 1) {
            *slot = r_odd;
        }
        if let Some(slot) = ri.get_mut(2 * blk) {
            *slot = r_even;
        }
    }

    let gm = inverse_dct_8(&ri);
    let prba24_target = [gm[2], gm[3], gm[4]];
    let prba58_target = [gm[5], gm[6], gm[7], gm[8]];
    let b3 = nearest_prba24(&prba24_target);
    let b4 = nearest_prba58(&prba58_target);

    // A block with fewer than six harmonics has fewer than four coefficients left.
    // Only those are compared (`ambe_encoder.cc:393-394`).
    let hoc_target = |blk: usize| -> [f32; 4] {
        [
            *cik.get(blk).and_then(|b| b.get(3)).unwrap_or(&0.0),
            *cik.get(blk).and_then(|b| b.get(4)).unwrap_or(&0.0),
            *cik.get(blk).and_then(|b| b.get(5)).unwrap_or(&0.0),
            *cik.get(blk).and_then(|b| b.get(6)).unwrap_or(&0.0),
        ]
    };
    let hoc_dims = |blk: usize| -> usize {
        let ji_val = *ji.get(blk).unwrap_or(&0);
        ji_val.saturating_sub(2).min(4)
    };
    let b5 = if hoc_dims(1) == 0 {
        0
    } else {
        nearest_hoc(&tables::HOC_B5_TABLE, &hoc_target(1), hoc_dims(1), 1)
    };
    let b6 = if hoc_dims(2) == 0 {
        0
    } else {
        nearest_hoc(&tables::HOC_B6_TABLE, &hoc_target(2), hoc_dims(2), 1)
    };
    let b7 = if hoc_dims(3) == 0 {
        0
    } else {
        nearest_hoc(&tables::HOC_B7_TABLE, &hoc_target(3), hoc_dims(3), 1)
    };
    // The frame has only the upper three bits of `b8`
    // (`mbelib/ambe3600x2400.c:436-440`), so only the even rows can be sent. OP25
    // searches all 16 (`ambe_encoder.cc:495`), and its frames have the lower three
    // bits of the row (`p25p2_vf.cc:39,45`), so its `b8` is another one.
    let b8 = if hoc_dims(4) == 0 {
        0
    } else {
        nearest_hoc(&tables::HOC_B8_TABLE, &hoc_target(4), hoc_dims(4), 2)
    };

    QuantizedSpectrum {
        b3,
        b4,
        b5,
        b6,
        b7,
        b8,
    }
}

/// The lengths of the four blocks for a number of harmonics, in the entries 1
/// to 4.
fn lookup_ji(big_l: usize) -> [usize; IDCT_BLOCKS + 1] {
    let mut ji = [0_usize; IDCT_BLOCKS + 1];
    let row = tables::LMPRBL_TABLE.get(big_l);
    for idx in 0..IDCT_BLOCKS {
        if let Some(slot) = ji.get_mut(idx + 1) {
            #[expect(
                clippy::cast_sign_loss,
                reason = "the lengths in the table are 0 to 17"
            )]
            {
                *slot = row.and_then(|r| r.get(idx)).copied().unwrap_or(0) as usize;
            }
        }
    }
    ji
}

/// The row nearest to `target` in its first `dims` columns. Only every
/// `stride`-th row is tried.
#[expect(clippy::cast_possible_truncation, reason = "the tables have 16 rows")]
fn nearest_hoc(table: &[[f32; 4]], target: &[f32; 4], dims: usize, stride: usize) -> u8 {
    debug_assert!(stride == 1 || stride == 2, "stride must be 1 or 2");
    debug_assert!((1..=4).contains(&dims), "dims must be 1..=4");
    let mut best_idx: u8 = 0;
    let mut best_err = f32::INFINITY;
    for (idx, row) in table.iter().enumerate().step_by(stride) {
        let mut err = 0.0_f32;
        for (r, t) in row.iter().zip(target.iter()).take(dims) {
            let d = r - t;
            let squared_distance = d * d;
            err += squared_distance;
        }
        if err < best_err {
            best_err = err;
            best_idx = idx as u8;
        }
    }
    best_idx
}

/// The reverse of `forward_dct_8` in [`crate::decode`]:
///
/// ```text
/// gm[m] = 1/8 * sum of ri[i] * cos(pi * (m - 1) * (i - 0.5) / 8)
/// ```
///
/// The entries count from 1. The decoder doubles all values but the first, so
/// all are divided by eight here.
#[expect(
    clippy::cast_precision_loss,
    reason = "a number up to 8 is exact in f32"
)]
fn inverse_dct_8(ri: &[f32; PRBA_BLOCKS + 1]) -> [f32; PRBA_BLOCKS + 1] {
    let mut gm = [0.0_f32; PRBA_BLOCKS + 1];
    let n = PRBA_BLOCKS as f32;
    for (m, gm_slot) in gm.iter_mut().enumerate().take(PRBA_BLOCKS + 1).skip(1) {
        let mut sum = 0.0_f32;
        for (i, &ri_val) in ri.iter().enumerate().take(PRBA_BLOCKS + 1).skip(1) {
            let angle = std::f32::consts::PI * (m as f32 - 1.0) * (i as f32 - 0.5) / n;
            let dct_component = ri_val * angle.cos();
            sum += dct_component;
        }
        *gm_slot = sum / n;
    }
    gm
}

/// The nearest row of [`tables::PRBA24_TABLE`].
#[expect(clippy::cast_possible_truncation, reason = "the table has 512 rows")]
fn nearest_prba24(target: &[f32; 3]) -> u16 {
    let mut best_idx: u16 = 0;
    let mut best_err = f32::INFINITY;
    for (idx, row) in tables::PRBA24_TABLE.iter().enumerate() {
        let mut err = 0.0_f32;
        for (r, t) in row.iter().zip(target.iter()) {
            let d = r - t;
            let squared_distance = d * d;
            err += squared_distance;
        }
        if err < best_err {
            best_err = err;
            best_idx = idx as u16;
        }
    }
    best_idx
}

/// The nearest row of [`tables::PRBA58_TABLE`].
#[expect(clippy::cast_possible_truncation, reason = "the table has 128 rows")]
fn nearest_prba58(target: &[f32; 4]) -> u8 {
    let mut best_idx: u8 = 0;
    let mut best_err = f32::INFINITY;
    for (idx, row) in tables::PRBA58_TABLE.iter().enumerate() {
        let mut err = 0.0_f32;
        for (r, t) in row.iter().zip(target.iter()) {
            let d = r - t;
            let squared_distance = d * d;
            err += squared_distance;
        }
        if err < best_err {
            best_err = err;
            best_idx = idx as u8;
        }
    }
    best_idx
}

#[cfg(test)]
mod tests {
    use super::{PrevFrameState, quantize_kernel as quantize, quantize_pitch};
    use crate::encode::pitch::PitchEstimate;
    use crate::encode::spectral::{MAX_HARMONICS, SpectralAmplitudes};
    use crate::encode::vuv::{MAX_BANDS, VuvDecisions};

    /// A sure pitch with this period.
    fn pitch(period_samples: f32) -> PitchEstimate {
        PitchEstimate {
            period_samples,
            f0_hz: 8000.0 / period_samples,
            confidence: 0.9,
        }
    }

    /// The first harmonics of a frame have these amplitudes, the others none.
    fn amplitudes(first: &[f32], num_harmonics: usize) -> SpectralAmplitudes {
        let mut magnitudes = [0.0; MAX_HARMONICS];
        for (slot, &amplitude) in magnitudes.iter_mut().zip(first) {
            *slot = amplitude;
        }
        SpectralAmplitudes {
            magnitudes,
            num_harmonics,
        }
    }

    #[test]
    fn silence_has_its_own_pitch_index() {
        let silence = PitchEstimate {
            confidence: 0.0,
            ..pitch(100.0)
        };
        assert_eq!(quantize_pitch(silence, 14), 124);
    }

    #[test]
    fn the_pitch_index_has_the_number_of_harmonics() {
        for harmonics in [18_u8, 24, 30, 40] {
            let index = quantize_pitch(pitch(40.0), harmonics.into());
            assert_eq!(
                crate::tables::L_TABLE.get(usize::from(index)),
                Some(&f32::from(harmonics)),
                "pitch index {index}"
            );
        }
    }

    #[test]
    fn a_frame_without_harmonics_has_valid_bits() {
        let vuv = VuvDecisions {
            voiced: [true; MAX_BANDS],
            num_bands: 8,
        };
        let outcome = quantize(pitch(40.0), vuv, &amplitudes(&[], 0), &PrevFrameState::ZERO);
        assert!(outcome.ambe_d.iter().all(|&bit| bit <= 1), "{outcome:?}");
    }

    /// The decoder makes an offset for each harmonic from `b3` to `b8`. The encoder
    /// chooses indices for these offsets that give them again. They are not always
    /// the same indices, since some rows of the tables are equal and short blocks
    /// do not use all columns.
    #[test]
    fn the_decoder_gets_the_shape_that_the_encoder_chose() {
        use super::{QuantizedSpectrum, quantize_spectrum};
        use crate::decode::decode_spectral_offsets;

        for harmonics in 9..=56 {
            for row in 0..512 {
                let sent = [
                    row,
                    row * 37 % 128,
                    row % 16,
                    row * 5 % 16,
                    row * 7 % 16,
                    row * 3 % 8 * 2,
                ];
                let offsets = decode_spectral_offsets(sent, harmonics);
                let mut from_zero = offsets;
                from_zero.rotate_left(1);
                let QuantizedSpectrum {
                    b3,
                    b4,
                    b5,
                    b6,
                    b7,
                    b8,
                } = quantize_spectrum(&from_zero, harmonics);
                let found = [b3, b4.into(), b5.into(), b6.into(), b7.into(), b8.into()];
                let again = decode_spectral_offsets(found.map(usize::from), harmonics);
                assert!(
                    offsets
                        .iter()
                        .zip(&again)
                        .all(|(a, b)| (a - b).abs() < 1e-4),
                    "{harmonics} harmonics: sent {sent:?}, found {found:?}"
                );
            }
        }
    }

    /// A frame cannot carry an odd `b8`.
    #[test]
    fn b8_is_always_even() {
        for row in 0..16 {
            let mut offsets = crate::decode::decode_spectral_offsets([0, 0, 0, 0, 0, row], 56);
            offsets.rotate_left(1);
            let found = super::quantize_spectrum(&offsets, 56);
            assert_eq!(found.b8 % 2, 0, "row {row}");
        }
    }

    /// The decoder reads the data bits that the encoder wrote, through error
    /// correction and interleaving.
    #[test]
    fn the_decoder_reads_the_data_bits_of_the_encoder() {
        use crate::ecc::ecc_encode;
        use crate::encode::pack::pack_kernel;
        use crate::frame::CorrectedFrame;
        use crate::unpack::AMBE_FRAME_BITS;

        let mut voiced = [false; MAX_BANDS];
        voiced[0] = true;
        let vuv = VuvDecisions {
            voiced,
            num_bands: 4,
        };
        let outcome = quantize(
            pitch(24.0),
            vuv,
            &amplitudes(&[6.0, 12.0, 5868.0], 11),
            &PrevFrameState::ZERO,
        );

        let mut codewords = [0; AMBE_FRAME_BITS];
        ecc_encode(&outcome.ambe_d, &mut codewords);
        let frame = CorrectedFrame::read(&pack_kernel(&codewords));
        assert_eq!(frame.data, outcome.ambe_d, "data bits");
        assert_eq!(frame.total_errors, 0, "corrected bits");
    }

    /// Amplitudes on another scale than OP25's would end at one end of the table.
    #[test]
    fn a_loud_voice_has_a_gain_in_the_middle_of_the_table() {
        let vuv = VuvDecisions {
            voiced: [true; MAX_BANDS],
            num_bands: 7,
        };
        let voice = [
            12000.0, 6000.0, 3500.0, 2000.0, 1200.0, 800.0, 500.0, 350.0, 260.0, 200.0, 160.0,
            130.0, 110.0, 95.0, 80.0, 70.0, 62.0, 55.0, 48.0, 42.0,
        ];
        let outcome = quantize(
            pitch(50.0),
            vuv,
            &amplitudes(&voice, 20),
            &PrevFrameState::ZERO,
        );
        let [_, _, b2, ..] = outcome.parameters();
        assert!((20..=50).contains(&b2), "b2 is {b2}");
    }

    #[test]
    fn the_state_for_the_next_frame_is_that_of_the_decoder() {
        use crate::params::MbeParams;

        let vuv = VuvDecisions {
            voiced: [true; MAX_BANDS],
            num_bands: 9,
        };
        let outcome = quantize(
            pitch(50.0),
            vuv,
            &amplitudes(&[3000.0, 800.0, 90.0, 1200.0], 25),
            &PrevFrameState::ZERO,
        );

        let mut decoded = MbeParams::new();
        let _status =
            crate::decode::decode_params(&outcome.ambe_d, &mut decoded, &MbeParams::new());
        assert_eq!(outcome.prev_l, decoded.l, "number of harmonics");
        assert_eq!(outcome.prev_log2_ml, decoded.log2_ml, "amplitudes");
    }

    #[test]
    fn the_voicing_of_a_band_counts_for_its_three_harmonics() {
        let mut voiced = [false; MAX_BANDS];
        voiced[7] = true;
        let vuv = VuvDecisions {
            voiced,
            num_bands: 10,
        };
        let logarithms = super::compute_lsa(60, &vuv, &amplitudes(&[5.0; 30], 30));
        let as_in_band_7: Vec<_> = (0..30)
            .zip(logarithms)
            .filter(|(_, logarithm)| logarithm.to_bits() == logarithms[21].to_bits())
            .map(|(harmonic, _)| harmonic)
            .collect();
        assert_eq!(as_in_band_7, [21, 22, 23]);
    }

    #[test]
    fn a_frame_with_only_voiced_bands_takes_the_last_row() {
        let mut voiced = [false; MAX_BANDS];
        voiced[..10].fill(true);
        let vuv = VuvDecisions {
            voiced,
            num_bands: 10,
        };
        let outcome = quantize(
            pitch(40.0),
            vuv,
            &amplitudes(&[0.05; 30], 30),
            &PrevFrameState::ZERO,
        );
        let [_, b1, ..] = outcome.parameters();
        assert_eq!(b1, 15);
    }
}
