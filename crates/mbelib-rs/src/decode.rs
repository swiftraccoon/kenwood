// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Reads the voice parameters out of the 49 data bits of a frame, a port of
//! `mbe_decodeAmbe2400Parms()` in mbelib (`ambe3600x2400.c`,
//! <https://github.com/szechyjs/mbelib>, ISC license).
//!
//! The bits hold nine indices, b0 to b8, at the places that [`crate::frame`]
//! lists:
//!
//! | Index | Bits | Table | Meaning |
//! |---|---|---|---|
//! | b0 | 7 | [`W0_TABLE`], [`L_TABLE`] | Pitch and number of harmonics. 120 to 123 is a lost frame, 124 and 125 silence, 126 and 127 a tone. |
//! | b1 | 4 | [`VUV_TABLE`] | Which parts of the spectrum are voiced, in steps of 500 Hz. |
//! | b2 | 6 | [`DG_TABLE`] | Gain. Half of the gain of the frame before is added. |
//! | b3 | 9 | [`PRBA24_TABLE`] | Shape of the spectrum, coefficients 2 to 4. |
//! | b4 | 7 | [`PRBA58_TABLE`] | Shape of the spectrum, coefficients 5 to 8. |
//! | b5, b6, b7 | 4 each | [`HOC_B5_TABLE`], [`HOC_B6_TABLE`], [`HOC_B7_TABLE`] | Finer shape of the first three blocks of harmonics. |
//! | b8 | 4 | [`HOC_B8_TABLE`] | Finer shape of the fourth block. The lowest bit is always 0 and not sent. |
//!
//! The coefficients become an offset for each harmonic
//! ([`decode_spectral_offsets`]). The amplitude is the offset, the gain and
//! 0.65 times what the frame before had at this frequency
//! ([`compute_magnitudes`]).
//!
//! The codec of DMR, YSF and NXDN, AMBE+2, has other bits and other tables and
//! is not here.
//!
//! [`W0_TABLE`]: crate::tables::W0_TABLE
//! [`L_TABLE`]: crate::tables::L_TABLE
//! [`VUV_TABLE`]: crate::tables::VUV_TABLE
//! [`DG_TABLE`]: crate::tables::DG_TABLE
//! [`PRBA24_TABLE`]: crate::tables::PRBA24_TABLE
//! [`PRBA58_TABLE`]: crate::tables::PRBA58_TABLE
//! [`HOC_B5_TABLE`]: crate::tables::HOC_B5_TABLE
//! [`HOC_B6_TABLE`]: crate::tables::HOC_B6_TABLE
//! [`HOC_B7_TABLE`]: crate::tables::HOC_B7_TABLE
//! [`HOC_B8_TABLE`]: crate::tables::HOC_B8_TABLE

use crate::ecc::AMBE_DATA_BITS;
use crate::math::CosOscillator;
use crate::params::{MAX_BANDS, MbeParams};
use crate::{FrameKind, frame, tables};

/// What [`decode_params`] found in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameStatus {
    /// Voice or silence. The parameters are filled in.
    Voice,
    /// A frame that its sender marked as lost (b0 from 120 to 123).
    Erasure,
    /// A tone (b0 126 or 127). The radios send it for a pure tone; a TH-D75 turns
    /// 440 Hz into index 14.
    Tone {
        /// From 5 to 122 one tone of `index * 31.25` Hz, and from 128 to 163 two tones,
        /// whose frequencies for D-STAR are not known. Other numbers have no meaning.
        index: u8,
        /// Amplitude from 0 to 255.
        volume: u8,
    },
}

/// Coefficients of the whole spectrum, with the first, which is always 0.
const PRBA_BLOCKS: usize = 8;

/// Blocks of harmonics.
const IDCT_BLOCKS: usize = 4;

/// Coefficients of a block that a frame carries. The others are 0.
const MAX_HOC_TERMS: usize = 6;

/// ln 2 to three digits.
const LN2_APPROX: f32 = 0.693;

/// How much of the gain of the frame before is added.
const GAIN_SMOOTH: f32 = 0.5;

/// How much of the amplitudes of the frame before is added, as logarithms.
const INTERP_WEIGHT: f32 = 0.65;

/// The pitch of a silence frame in cycles per sample, and its harmonics.
const SILENCE_PITCH: (f32, usize) = (1.0 / 32.0, 14);

/// What a frame with the pitch code `b0` carries.
pub(crate) const fn frame_kind(b0: usize) -> FrameKind {
    match b0 {
        126 | 127 => FrameKind::Tone,
        120..=123 => FrameKind::Erasure,
        _ => FrameKind::Voice,
    }
}

/// Whether `b0` is one of the two codes for silence.
const fn is_silence(b0: usize) -> bool {
    matches!(b0, 124 | 125)
}

/// The pitch in cycles per sample and the number of harmonics of a voice frame.
pub(crate) fn pitch(b0: usize) -> (f32, usize) {
    if is_silence(b0) {
        SILENCE_PITCH
    } else {
        tables::pitch(b0)
    }
}

/// Fills `cur` from the data bits and the frame before.
///
/// For a lost frame and for a tone `cur` stays as it was.
pub(crate) fn decode_params(
    ambe_d: &[u8; AMBE_DATA_BITS],
    cur: &mut MbeParams,
    prev: &MbeParams,
) -> FrameStatus {
    let [b0, b1, b2, spectrum @ ..] = frame::parameters(ambe_d);
    match frame_kind(b0) {
        FrameKind::Voice => {}
        FrameKind::Erasure => return FrameStatus::Erasure,
        FrameKind::Tone => return decode_tone(ambe_d),
    }
    let silence = is_silence(b0);
    let (f0, harmonics) = pitch(b0);
    cur.w0 = f0 * std::f32::consts::TAU;
    cur.l = harmonics;
    let unvc: f32 = 0.2046 / cur.w0.sqrt();

    decode_vuv(b1, f0, silence, cur);

    let delta_gamma = *tables::DG_TABLE.get(b2).unwrap_or(&0.0);
    cur.gamma = GAIN_SMOOTH.mul_add(prev.gamma, delta_gamma);

    let tl = decode_spectral_offsets(spectrum, cur.l);

    compute_magnitudes(cur, prev, &tl, unvc);

    FrameStatus::Voice
}

/// Sets which harmonics are voiced. An entry of the row stands for 500 Hz.
fn decode_vuv(b1: usize, f0: f32, silence: bool, cur: &mut MbeParams) {
    let vuv_row = tables::VUV_TABLE.get(b1);
    for l in 1..=cur.l {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "rounds down a number from 0 to 7"
        )]
        let jl = (l as f32 * 16.0 * f0) as usize;

        if let Some(slot) = cur.vl.get_mut(l) {
            if silence {
                *slot = false;
            } else {
                let voiced = vuv_row.and_then(|row| row.get(jl)).copied().unwrap_or(0);
                *slot = voiced == 1;
            }
        }
    }
}

/// Makes an offset for each harmonic from b3 to b8, a binary logarithm. The
/// entries count from 1.
///
/// b3 and b4 give the first two coefficients of the four blocks, b5 to b8 the
/// next four of one block each. An inverse cosine transform for each block
/// makes the offsets.
pub(crate) fn decode_spectral_offsets(spectrum: [usize; 6], big_l: usize) -> [f32; MAX_BANDS] {
    let [b3, b4, b5, b6, b7, b8] = spectrum;

    let gm = assemble_gm(b3, b4);

    let ri = forward_dct_8(&gm);

    // Entry `[block][k]` is coefficient `k` of a block, both counted from 1.
    let rconst: f32 = 1.0 / (2.0 * std::f32::consts::SQRT_2);
    let mut cik = [[0.0_f32; MAX_HOC_TERMS + 1]; IDCT_BLOCKS + 1];
    for blk in 1..=IDCT_BLOCKS {
        let r_odd = *ri.get(2 * blk - 1).unwrap_or(&0.0);
        let r_even = *ri.get(2 * blk).unwrap_or(&0.0);
        if let Some(block) = cik.get_mut(blk) {
            if let Some(c) = block.get_mut(1) {
                let pair_sum = r_odd + r_even;
                *c = 0.5 * pair_sum;
            }
            if let Some(c) = block.get_mut(2) {
                *c = rconst * (r_odd - r_even);
            }
        }
    }

    let ji = lookup_ji(big_l);

    let hoc_tables: [&[[f32; 4]]; 4] = [
        &tables::HOC_B5_TABLE,
        &tables::HOC_B6_TABLE,
        &tables::HOC_B7_TABLE,
        &tables::HOC_B8_TABLE,
    ];
    let hoc_indices = [b5, b6, b7, b8];
    for blk in 0..IDCT_BLOCKS {
        let ji_val = *ji.get(blk + 1).unwrap_or(&0);
        let hoc_row = hoc_tables
            .get(blk)
            .and_then(|table| table.get(*hoc_indices.get(blk).unwrap_or(&0)));
        if let Some(block) = cik.get_mut(blk + 1) {
            for k in 3..=ji_val {
                if let Some(c) = block.get_mut(k) {
                    *c = if k > MAX_HOC_TERMS {
                        0.0
                    } else {
                        hoc_row
                            .and_then(|row| row.get(k - 3))
                            .copied()
                            .unwrap_or(0.0)
                    };
                }
            }
        }
    }

    inverse_dct_blocks(&cik, &ji)
}

/// The eight coefficients of the whole spectrum, in the entries 1 to 8.
fn assemble_gm(b3: usize, b4: usize) -> [f32; PRBA_BLOCKS + 1] {
    let mut gm = [0.0_f32; PRBA_BLOCKS + 1];
    let prba24 = tables::PRBA24_TABLE.get(b3);
    let prba58 = tables::PRBA58_TABLE.get(b4);

    for (dst_idx, src_idx) in [(2, 0), (3, 1), (4, 2)] {
        if let Some(slot) = gm.get_mut(dst_idx) {
            *slot = prba24
                .and_then(|row| row.get(src_idx))
                .copied()
                .unwrap_or(0.0);
        }
    }
    for (dst_idx, src_idx) in [(5, 0), (6, 1), (7, 2), (8, 3)] {
        if let Some(slot) = gm.get_mut(dst_idx) {
            *slot = prba58
                .and_then(|row| row.get(src_idx))
                .copied()
                .unwrap_or(0.0);
        }
    }
    gm
}

/// A cosine transform of eight values, in the entries 1 to 8:
///
/// ```text
/// ri[i] = sum of a * gm[m] * cos(pi * (m - 1) * (i - 0.5) / 8), a = 1 for m = 1, or else 2
/// ```
fn forward_dct_8(gm: &[f32; PRBA_BLOCKS + 1]) -> [f32; PRBA_BLOCKS + 1] {
    let mut ri = [0.0_f32; PRBA_BLOCKS + 1];
    for i in 1..=PRBA_BLOCKS {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 8 is exact in f32"
        )]
        let step = std::f32::consts::PI * (i as f32 - 0.5) / PRBA_BLOCKS as f32;
        let mut osc = CosOscillator::new(0.0, step);
        let mut sum = 0.0_f32;
        for m in 1..=PRBA_BLOCKS {
            let am: f32 = if m == 1 { 1.0 } else { 2.0 };
            let gm_val = *gm.get(m).unwrap_or(&0.0);
            sum = (am * gm_val).mul_add(osc.tick(), sum);
        }
        if let Some(slot) = ri.get_mut(i) {
            *slot = sum;
        }
    }
    ri
}

/// The lengths of the four blocks for a number of harmonics, in the entries 1
/// to 4.
fn lookup_ji(big_l: usize) -> [usize; IDCT_BLOCKS + 1] {
    let mut ji = [0_usize; IDCT_BLOCKS + 1];
    let lmprbl_row = tables::LMPRBL_TABLE.get(big_l);
    for idx in 0..IDCT_BLOCKS {
        #[expect(
            clippy::cast_sign_loss,
            reason = "the lengths in the table are 0 to 17"
        )]
        if let Some(slot) = ji.get_mut(idx + 1) {
            *slot = lmprbl_row
                .and_then(|row| row.get(idx))
                .copied()
                .unwrap_or(0) as usize;
        }
    }
    ji
}

/// Turns the coefficients of each block back into a value for each of its
/// harmonics.
///
/// ```text
/// tl[j] = sum of a * cik[k] * cos(pi * (k - 1) * (j - 0.5) / length), a = 1 for k = 1, or else 2
/// ```
fn inverse_dct_blocks(
    cik: &[[f32; MAX_HOC_TERMS + 1]; IDCT_BLOCKS + 1],
    ji: &[usize; IDCT_BLOCKS + 1],
) -> [f32; MAX_BANDS] {
    let mut tl = [0.0_f32; MAX_BANDS];
    let mut l_idx = 1_usize;

    for i in 1..=IDCT_BLOCKS {
        let ji_val = *ji.get(i).unwrap_or(&0);
        if ji_val == 0 {
            continue;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 17 is exact in f32"
        )]
        let inv_ji = 1.0 / ji_val as f32;
        for j in 1..=ji_val {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a number up to 17 is exact in f32"
            )]
            let step = std::f32::consts::PI * (j as f32 - 0.5) * inv_ji;
            let mut osc = CosOscillator::new(0.0, step);
            let mut sum = 0.0_f32;
            for k in 1..=ji_val {
                let ak: f32 = if k == 1 { 1.0 } else { 2.0 };
                let cik_val = cik
                    .get(i)
                    .and_then(|block| block.get(k))
                    .copied()
                    .unwrap_or(0.0);
                sum = (ak * cik_val).mul_add(osc.tick(), sum);
            }
            if let Some(slot) = tl.get_mut(l_idx) {
                *slot = sum;
            }
            l_idx += 1;
        }
    }
    tl
}

/// Fills in the amplitudes (equations 40 to 43 of the AMBE specification).
///
/// The offsets and the prediction from the frame before are taken without their
/// means, so that the gain alone says how loud the frame is.
fn compute_magnitudes(cur: &mut MbeParams, prev: &MbeParams, tl: &[f32; MAX_BANDS], unvc: f32) {
    let big_l = cur.l;

    let mut prev_log2_ml = prev.log2_ml;
    let mut prev_ml = prev.ml;

    // Above its last harmonic the frame before counts as constant, and below its
    // first one, too.
    if big_l > prev.l && prev.l > 0 {
        let last_log2 = *prev_log2_ml.get(prev.l).unwrap_or(&0.0);
        let last_ml = *prev_ml.get(prev.l).unwrap_or(&0.0);
        for l in (prev.l + 1)..=big_l {
            if let Some(s) = prev_log2_ml.get_mut(l) {
                *s = last_log2;
            }
            if let Some(s) = prev_ml.get_mut(l) {
                *s = last_ml;
            }
        }
    }

    let log2_1 = *prev_log2_ml.get(1).unwrap_or(&0.0);
    if let Some(s) = prev_log2_ml.get_mut(0) {
        *s = log2_1;
    }
    let ml_1 = *prev_ml.get(1).unwrap_or(&0.0);
    if let Some(s) = prev_ml.get_mut(0) {
        *s = ml_1;
    }

    // Where each harmonic lay in the frame before, and the mean of the prediction.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a number up to 56 is exact in f32"
    )]
    let prev_l_f32 = prev.l as f32;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a number up to 56 is exact in f32"
    )]
    let cur_l_f32 = big_l as f32;

    let mut intkl = [0_usize; MAX_BANDS];
    let mut deltal = [0.0_f32; MAX_BANDS];
    let mut sum43 = 0.0_f32;

    for l in 1..=big_l {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 56 is exact in f32"
        )]
        let flo = (prev_l_f32 / cur_l_f32) * l as f32;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounds down a number from 0 to 56"
        )]
        let int_k = flo as usize;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 56 is exact in f32"
        )]
        let delta = flo - int_k as f32;

        if let Some(s) = intkl.get_mut(l) {
            *s = int_k;
        }
        if let Some(s) = deltal.get_mut(l) {
            *s = delta;
        }

        let pk = *prev_log2_ml.get(int_k).unwrap_or(&0.0);
        let pk1 = *prev_log2_ml.get(int_k + 1).unwrap_or(&0.0);
        sum43 += (1.0 - delta).mul_add(pk, delta * pk1);
    }
    sum43 *= INTERP_WEIGHT / cur_l_f32;

    // The gain less the mean of the offsets.
    let mut sum42 = 0.0_f32;
    for l in 1..=big_l {
        sum42 += *tl.get(l).unwrap_or(&0.0);
    }
    sum42 /= cur_l_f32;
    let big_gamma = 0.5_f32.mul_add(-cur_l_f32.log2(), cur.gamma) - sum42;

    for l in 1..=big_l {
        let int_k = *intkl.get(l).unwrap_or(&0);
        let delta = *deltal.get(l).unwrap_or(&0.0);
        let tl_val = *tl.get(l).unwrap_or(&0.0);

        let pk = *prev_log2_ml.get(int_k).unwrap_or(&0.0);
        let pk1 = *prev_log2_ml.get(int_k + 1).unwrap_or(&0.0);
        let c1 = INTERP_WEIGHT * (1.0 - delta) * pk;
        let c2 = INTERP_WEIGHT * delta * pk1;

        let log2_val = tl_val + c1 + c2 - sum43 + big_gamma;
        if let Some(s) = cur.log2_ml.get_mut(l) {
            *s = log2_val;
        }

        let linear_base = (LN2_APPROX * log2_val).exp();
        let is_voiced = cur.vl.get(l).copied().unwrap_or(false);
        if let Some(s) = cur.ml.get_mut(l) {
            *s = if is_voiced {
                linear_base
            } else {
                unvc * linear_base
            };
        }
    }
}

/// Reads the index and the volume of a tone (`mbelib/ambe3600x2400.c:176-218`).
///
/// The top three bits of the index come out of a table with the bits 6 to 8.
fn decode_tone(ambe_d: &[u8; AMBE_DATA_BITS]) -> FrameStatus {
    const T7: [usize; 8] = [1, 0, 0, 0, 0, 1, 1, 1];
    const T6: [usize; 8] = [0, 0, 0, 1, 1, 1, 1, 0];
    const T5: [usize; 8] = [0, 0, 1, 0, 1, 1, 0, 1];

    let key = frame::number(ambe_d, &[6, 7, 8]);
    let index = (T7.get(key).copied().unwrap_or(0) << 7)
        | (T6.get(key).copied().unwrap_or(0) << 6)
        | (T5.get(key).copied().unwrap_or(0) << 5)
        | frame::number(ambe_d, &[9, 42, 43, 10, 11]);
    let volume = frame::number(ambe_d, &[12, 13, 14, 15, 16, 44, 45, 17]);

    #[expect(clippy::cast_possible_truncation, reason = "both have eight bits")]
    FrameStatus::Tone {
        index: index as u8,
        volume: volume as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MbeParams;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn zero_input_produces_valid_params() -> TestResult {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();

        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert_eq!(
            status,
            FrameStatus::Voice,
            "all-zero input should be valid voice"
        );

        let table_f0 = *tables::W0_TABLE.first().ok_or("W0_TABLE[0] missing")?;
        let expected_w0 = table_f0 * std::f32::consts::TAU;
        assert!(
            (cur.w0 - expected_w0).abs() < 1e-6,
            "w0 mismatch: got {}, expected {expected_w0}",
            cur.w0,
        );

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "L_TABLE values are whole numbers 9..=56"
        )]
        let expected_l = *tables::L_TABLE.first().ok_or("L_TABLE[0] missing")? as usize;
        assert_eq!(cur.l, expected_l, "L mismatch for b0=0");

        let expected_gamma = *tables::DG_TABLE.first().ok_or("DG_TABLE[0] missing")?;
        assert!(
            (cur.gamma - expected_gamma).abs() < 1e-6,
            "gamma mismatch: got {}, expected {expected_gamma}",
            cur.gamma,
        );

        Ok(())
    }

    #[test]
    fn b0_zero_correct_w0_and_l() -> TestResult {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();

        let _status = decode_params(&ambe_d, &mut cur, &prev);

        let table_f0 = *tables::W0_TABLE.first().ok_or("W0_TABLE[0] missing")?;
        let expected_w0 = table_f0 * std::f32::consts::TAU;
        assert!(
            (cur.w0 - expected_w0).abs() < 1e-6,
            "w0 for b0=0: got {}, expected {expected_w0}",
            cur.w0,
        );
        assert_eq!(cur.l, 9, "L for b0=0 should be 9");

        Ok(())
    }

    /// Row 0 of the table is all noise.
    #[test]
    fn b1_vuv_mapping() -> TestResult {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();

        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert_eq!(status, FrameStatus::Voice);

        for l in 1..=cur.l {
            assert!(
                !*cur.vl.get(l).ok_or("vl out of bounds")?,
                "band {l} should be unvoiced for b1=0"
            );
        }

        Ok(())
    }

    #[test]
    fn erasure_frame_detection() {
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();
        let mut ambe_d = [0u8; AMBE_DATA_BITS];

        for idx in [0, 1, 2, 3] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }

        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert_eq!(status, FrameStatus::Erasure, "b0=120 should be erasure");
    }

    #[test]
    fn tone_frame_detection() {
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();
        let mut ambe_d = [0u8; AMBE_DATA_BITS];

        // All bits of b0: 127.
        for idx in [0, 1, 2, 3, 4, 5, 48] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }

        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert!(
            matches!(status, FrameStatus::Tone { .. }),
            "b0=127 should be tone, got {status:?}"
        );
    }

    #[test]
    fn tone_frame_index_and_volume_bits() {
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();
        let mut ambe_d = [0u8; AMBE_DATA_BITS];
        // 126.
        for idx in [0, 1, 2, 3, 4, 5] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }
        // The bits 6 to 8 are 001, which stands for 000 at the top of the index.
        for idx in [8, 42, 43, 10] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }
        for idx in [13, 14, 44] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }
        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert!(
            matches!(
                status,
                FrameStatus::Tone {
                    index: 14,
                    volume: 100
                }
            ),
            "expected index 14 / volume 100, got {status:?}"
        );
    }

    #[test]
    fn silence_frame_parameters() -> TestResult {
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();
        let mut ambe_d = [0u8; AMBE_DATA_BITS];

        for idx in [0, 1, 2, 3, 4] {
            if let Some(b) = ambe_d.get_mut(idx) {
                *b = 1;
            }
        }

        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert_eq!(status, FrameStatus::Voice, "silence is read like voice");
        assert_eq!(cur.l, 14, "silence L should be 14");
        assert!(
            (cur.w0 - std::f32::consts::TAU / 32.0).abs() < 1e-6,
            "silence w0 should be 2*pi/32"
        );

        for l in 1..=cur.l {
            assert!(
                !*cur.vl.get(l).ok_or("vl out of bounds")?,
                "band {l} should be unvoiced in silence frame"
            );
        }

        Ok(())
    }

    #[test]
    fn deterministic_output() {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let prev = MbeParams::new();

        let mut cur1 = MbeParams::new();
        let mut cur2 = MbeParams::new();

        let s1 = decode_params(&ambe_d, &mut cur1, &prev);
        let s2 = decode_params(&ambe_d, &mut cur2, &prev);

        assert_eq!(s1, s2, "status codes must match");
        assert_eq!(cur1.w0.to_bits(), cur2.w0.to_bits(), "w0 must match");
        assert_eq!(cur1.l, cur2.l, "l must match");
        assert_eq!(
            cur1.gamma.to_bits(),
            cur2.gamma.to_bits(),
            "gamma must match"
        );
        assert_eq!(cur1.vl, cur2.vl, "vl must match");

        for l in 0..MAX_BANDS {
            let ml1 = cur1.ml.get(l).copied().unwrap_or(0.0);
            let ml2 = cur2.ml.get(l).copied().unwrap_or(0.0);
            assert_eq!(ml1.to_bits(), ml2.to_bits(), "ml[{l}] must match");

            let log1 = cur1.log2_ml.get(l).copied().unwrap_or(0.0);
            let log2_val = cur2.log2_ml.get(l).copied().unwrap_or(0.0);
            assert_eq!(
                log1.to_bits(),
                log2_val.to_bits(),
                "log2_ml[{l}] must match"
            );
        }
    }

    #[test]
    fn gain_smoothing_with_nonzero_prev() -> TestResult {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let mut prev = MbeParams::new();
        prev.gamma = 4.0;
        prev.l = 9;

        let mut cur = MbeParams::new();
        let status = decode_params(&ambe_d, &mut cur, &prev);
        assert_eq!(status, FrameStatus::Voice);

        let dg = *tables::DG_TABLE.first().ok_or("DG_TABLE[0] missing")?;
        let expected = 0.5_f32.mul_add(4.0, dg);
        assert!(
            (cur.gamma - expected).abs() < 1e-6,
            "gamma: got {}, expected {expected}",
            cur.gamma,
        );

        Ok(())
    }

    #[test]
    fn prba_coefficients_b3_b4_zero() -> TestResult {
        let ambe_d = [0u8; AMBE_DATA_BITS];
        let prev = MbeParams::new();
        let mut cur = MbeParams::new();

        let _status = decode_params(&ambe_d, &mut cur, &prev);

        let prba24 = tables::PRBA24_TABLE.first().ok_or("PRBA24_TABLE[0]")?;
        let prba58 = tables::PRBA58_TABLE.first().ok_or("PRBA58_TABLE[0]")?;

        let has_nonzero_ml = (1..=cur.l).any(|l| cur.ml.get(l).copied().unwrap_or(0.0) != 0.0);
        assert!(
            has_nonzero_ml,
            "at least one ml band should be non-zero; PRBA24[0]={prba24:?}, PRBA58[0]={prba58:?}"
        );

        Ok(())
    }
}
