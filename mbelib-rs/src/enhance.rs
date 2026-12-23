// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Sharpens the spectrum of a frame.
//!
//! A port of `mbe_spectralAmpEnhance()` in szechyjs/mbelib (ISC license), with
//! the faster cosine of arancormonk/mbelib-neo
//! (<https://github.com/arancormonk/mbelib-neo>, GPL-2.0-or-later).

use crate::SynthesisTuning;
use crate::params::MbeParams;

/// Makes strong harmonics stronger against weak ones, and keeps the energy of
/// the frame.
///
/// Each harmonic is multiplied with a weight from 0.5 to 1.2, but the lowest
/// eighth stays as it is:
///
/// ```text
/// sqrt(ml[l]) * (0.96 * pi * (r0^2 + r1^2 - 2 * r0 * r1 * cos(w0 * l))
///                / (w0 * r0 * (r0^2 - r1^2))) ^ 0.25
/// ```
///
/// `r0` is the sum of `ml[l]^2`, and `r1` that of `ml[l]^2 * cos(w0 * l)`.
/// `tuning` can have other numbers in the place of 0.96, 0.25, 0.5 and 1.2.
/// Then the weights of the TH-D75 follow, if it asks for them.
pub(crate) fn spectral_amp_enhance(params: &mut MbeParams, tuning: &SynthesisTuning) {
    let big_l = params.l;
    if big_l == 0 {
        return;
    }

    // `cos(w0 * l)`, computed like [`crate::math::CosOscillator`].
    let cos_tab: [f32; 57] = {
        let mut tab = [0.0_f32; 57];
        let (s_step, c_step) = params.w0.sin_cos();
        let mut c = 1.0_f32;
        let mut s = 0.0_f32;
        for l in 1..=big_l.min(56) {
            let c_next = c.mul_add(c_step, -s * s_step);
            let s_next = s.mul_add(c_step, c * s_step);
            c = c_next;
            s = s_next;
            if let Some(slot) = tab.get_mut(l) {
                *slot = c;
            }
        }
        tab
    };

    let mut rm0: f32 = 0.0;
    let mut rm1: f32 = 0.0;
    for l in 1..=big_l {
        let ml = *params.ml.get(l).unwrap_or(&0.0);
        let ml_sq = ml * ml;
        rm0 += ml_sq;
        let cos_w0l = cos_tab.get(l).copied().unwrap_or(0.0);
        rm1 = ml_sq.mul_add(cos_w0l, rm1);
    }

    let rm0_sq = rm0 * rm0;
    let rm1_sq = rm1 * rm1;

    for l in 1..=big_l {
        let ml = *params.ml.get(l).unwrap_or(&0.0);
        if ml == 0.0 {
            continue;
        }

        let cos_w0l = cos_tab.get(l).copied().unwrap_or(0.0);

        let numerator = tuning.enhance_alpha
            * std::f32::consts::PI
            * (2.0 * rm0 * rm1).mul_add(-cos_w0l, rm0_sq + rm1_sq);
        let denominator = params.w0 * rm0 * (rm0_sq - rm1_sq);

        // The formula has no result.
        if denominator.abs() < f32::EPSILON {
            continue;
        }

        let wl = ml.sqrt() * (numerator / denominator).powf(tuning.enhance_exponent);

        if 8 * l <= big_l {
            // The lowest eighth stays as it is.
        } else if wl > tuning.enhance_clamp_hi {
            if let Some(slot) = params.ml.get_mut(l) {
                *slot = tuning.enhance_clamp_hi * ml;
            }
        } else if wl < tuning.enhance_clamp_lo {
            if let Some(slot) = params.ml.get_mut(l) {
                *slot = tuning.enhance_clamp_lo * ml;
            }
        } else if let Some(slot) = params.ml.get_mut(l) {
            *slot = wl * ml;
        }
    }

    let mut sum: f32 = 0.0;
    for l in 1..=big_l {
        let ml = params.ml.get(l).copied().unwrap_or(0.0).abs();
        let band_energy = ml * ml;
        sum += band_energy;
    }

    let gamma = if sum == 0.0 { 1.0 } else { (rm0 / sum).sqrt() };

    for l in 1..=big_l {
        if let Some(slot) = params.ml.get_mut(l) {
            *slot *= gamma;
        }
    }

    #[cfg(feature = "kenwood-tables")]
    if tuning.envelope_postfilter == crate::EnvelopePostfilter::Kenwood {
        apply_kenwood_envelope_postfilter(params);
    }
}

/// Multiplies each harmonic with the weight that the TH-D75 has for its
/// frequency, and keeps the energy of the frame.
///
/// Entry `n` of
/// [`ENVELOPE_WEIGHTS`](crate::encode::kenwood::support::ENVELOPE_WEIGHTS)
/// stands for `n * 4000 / 102` Hz. The weights rise from 0.87 at 80 Hz to 1 at
/// 2 kHz and fall to 0.83 at 3.9 kHz. The harmonics of a frame fall on the
/// entries 2 to 100, so the zeros at both ends are not used.
#[cfg(feature = "kenwood-tables")]
fn apply_kenwood_envelope_postfilter(params: &mut MbeParams) {
    use crate::encode::kenwood::support::ENVELOPE_WEIGHTS;
    let big_l = params.l;
    if big_l == 0 {
        return;
    }
    let total_pre: f32 = (1..=big_l)
        .map(|l| {
            let m = params.ml.get(l).copied().unwrap_or(0.0);
            m * m
        })
        .sum();
    if total_pre == 0.0 {
        return;
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a harmonic number up to 56 is exact in f32, and the index is a whole \
                  number that is not negative"
    )]
    let map_idx = |l: usize| -> usize {
        let w0_l = params.w0 * l as f32;
        let scale = 102.0 / std::f32::consts::PI;
        let idx_f = (w0_l * scale).round();
        let idx = if idx_f.is_finite() && idx_f >= 0.0 {
            idx_f as usize
        } else {
            0
        };
        idx.min(ENVELOPE_WEIGHTS.len() - 1)
    };

    for l in 1..=big_l {
        let idx = map_idx(l);
        let weight = ENVELOPE_WEIGHTS.get(idx).copied().unwrap_or(1.0);
        if let Some(slot) = params.ml.get_mut(l) {
            *slot *= weight;
        }
    }

    let total_post: f32 = (1..=big_l)
        .map(|l| {
            let m = params.ml.get(l).copied().unwrap_or(0.0);
            m * m
        })
        .sum();
    if total_post > 0.0 {
        let renorm = (total_pre / total_post).sqrt();
        for l in 1..=big_l {
            if let Some(slot) = params.ml.get_mut(l) {
                *slot *= renorm;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MbeParams;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn zero_magnitude_unchanged() {
        let mut params = MbeParams::new();
        params.l = 12;
        params.w0 = 0.04;

        spectral_amp_enhance(&mut params, &SynthesisTuning::PARITY);

        for l in 1..=params.l {
            let ml = params.ml.get(l).copied().unwrap_or(f32::NAN);
            assert!(ml == 0.0, "band {l} should remain zero, got {ml}");
        }
    }

    #[test]
    fn single_band_energy_preserved() -> TestResult {
        let mut params = MbeParams::new();
        params.l = 12;
        params.w0 = 0.04;
        let original_ml = 1.5_f32;
        let band = 10;
        if let Some(slot) = params.ml.get_mut(band) {
            *slot = original_ml;
        }

        let original_energy = original_ml * original_ml;
        spectral_amp_enhance(&mut params, &SynthesisTuning::PARITY);

        let enhanced_ml = *params.ml.get(band).ok_or("ml out of bounds")?;
        let enhanced_energy = enhanced_ml * enhanced_ml;

        assert!(
            (enhanced_energy - original_energy).abs() < 1e-4,
            "energy not preserved: original={original_energy}, enhanced={enhanced_energy}"
        );

        Ok(())
    }

    #[test]
    fn gamma_normalization_preserves_total_energy() {
        let mut params = MbeParams::new();
        params.l = 20;
        params.w0 = 0.03;

        for l in 1..=params.l {
            if let Some(slot) = params.ml.get_mut(l) {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a number up to 20 is exact in f32"
                )]
                {
                    *slot = (l as f32).mul_add(0.1, 0.5);
                }
            }
        }

        let original_energy: f32 = (1..=params.l)
            .map(|l| {
                let ml = params.ml.get(l).copied().unwrap_or(0.0);
                ml * ml
            })
            .sum();

        spectral_amp_enhance(&mut params, &SynthesisTuning::PARITY);

        let enhanced_energy: f32 = (1..=params.l)
            .map(|l| {
                let ml = params.ml.get(l).copied().unwrap_or(0.0);
                ml * ml
            })
            .sum();

        let rel_error = ((enhanced_energy - original_energy) / original_energy).abs();
        assert!(
            rel_error < 1e-4,
            "total energy changed too much: original={original_energy}, \
             enhanced={enhanced_energy}, relative error={rel_error}"
        );
    }

    #[test]
    fn zero_l_is_noop() {
        let mut params = MbeParams::new();
        params.l = 0;
        params.w0 = 0.04;

        spectral_amp_enhance(&mut params, &SynthesisTuning::PARITY);

        assert_eq!(params.l, 0);
    }

    /// The loud harmonic gets the greatest weight, the quiet ones the least.
    #[test]
    fn the_weights_stay_between_a_half_and_1_2() {
        let mut params = MbeParams::new();
        params.l = 16;
        params.w0 = 0.03;
        for (l, ml) in params.ml.iter_mut().enumerate().skip(1).take(16) {
            *ml = if l == 8 { 10.0 } else { 0.01 };
        }
        let before = params.ml;

        spectral_amp_enhance(&mut params, &SynthesisTuning::PARITY);

        let weights: Vec<f32> = params
            .ml
            .iter()
            .zip(before)
            .skip(1)
            .take(16)
            .map(|(after, before)| after / before)
            .collect();
        let greatest = weights.iter().copied().fold(0.0, f32::max);
        let least = weights.iter().copied().fold(f32::INFINITY, f32::min);
        assert!((greatest / least - 1.2 / 0.5).abs() < 1e-3, "{weights:?}");
    }

    #[test]
    fn deterministic_output() {
        let make_params = || {
            let mut p = MbeParams::new();
            p.l = 15;
            p.w0 = 0.035;
            for l in 1..=p.l {
                if let Some(slot) = p.ml.get_mut(l) {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "a number up to 15 is exact in f32"
                    )]
                    {
                        *slot = (l as f32).mul_add(0.05, 0.3);
                    }
                }
            }
            p
        };

        let mut p1 = make_params();
        let mut p2 = make_params();

        spectral_amp_enhance(&mut p1, &SynthesisTuning::PARITY);
        spectral_amp_enhance(&mut p2, &SynthesisTuning::PARITY);

        for l in 1..=p1.l {
            let ml1 = p1.ml.get(l).copied().unwrap_or(f32::NAN);
            let ml2 = p2.ml.get(l).copied().unwrap_or(f32::NAN);
            assert_eq!(
                ml1.to_bits(),
                ml2.to_bits(),
                "band {l}: ml mismatch ({ml1} vs {ml2})"
            );
        }
    }

    #[cfg(feature = "kenwood-tables")]
    #[test]
    fn the_weights_of_the_th_d75_keep_the_energy() {
        use crate::EnvelopePostfilter;

        let sharpened = |postfilter| {
            let mut params = MbeParams::new();
            params.l = 24;
            // 125 Hz.
            params.w0 = std::f32::consts::PI / 32.0;
            for ml in params.ml.iter_mut().skip(1).take(24) {
                *ml = 1.5;
            }
            let tuning = SynthesisTuning::PARITY.with_envelope_postfilter(postfilter);
            spectral_amp_enhance(&mut params, &tuning);
            params.ml
        };
        let without = sharpened(EnvelopePostfilter::Reference);
        let with = sharpened(EnvelopePostfilter::Kenwood);

        let energy = |ml: [f32; 57]| {
            ml.map(|amplitude| amplitude * amplitude)
                .iter()
                .sum::<f32>()
        };
        assert!(
            (energy(with) / energy(without) - 1.0).abs() < 1e-4,
            "energy with the weights {}, without {}",
            energy(with),
            energy(without)
        );
        // Harmonic 1 has the weight 0.880 and harmonic 16, at 2 kHz, the weight 1.
        let ratio = (with[1] / without[1]) / (with[16] / without[16]);
        assert!((ratio - 0.880).abs() < 1e-3, "ratio of the weights {ratio}");
    }
}
