// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2025 arancormonk (mbelib-neo)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Makes the sound of a frame from its parameters.
//!
//! - A voiced harmonic is a cosine wave. That of the frame before fades out
//!   while that of this frame fades in. If the pitch hardly changes, the first
//!   seven harmonics are one wave instead whose frequency and amplitude move
//!   (algorithms 134 to 138 of JMBE).
//! - All unvoiced harmonics together are filtered noise
//!   ([`crate::unvoiced_fft`]).
//!
//! A port of `mbe_synthesizeSpeechf` in szechyjs/mbelib (ISC license), with the
//! parts from JMBE as in arancormonk/mbelib-neo (`mbelib.c`, GPL-2.0-or-later).

use crate::math::CosOscillator;
use crate::params::MbeParams;
use crate::tables;
use crate::unvoiced_fft;

/// Samples in a frame, 20 ms at 8 kHz.
pub(crate) const FRAME_SAMPLES: usize = 160;

/// The largest sample, 95 % of the full scale, since samples are multiplied by
/// 7 later. `MBE_AUDIO_SOFT_CLIP_FLOAT` in mbelib-neo.
const SOFT_CLIP_FLOAT: f32 = (0.95 * 32_767.0) / 7.0;

/// Makes an angle from 0 to 2π of a value of the noise generator (algorithm
/// 140).
const NOISE_PHASE_SCALE: f32 = std::f32::consts::TAU / 53_125.0;

/// The pitch hardly changes if it moves by less than this share.
const STABLE_PITCH_FRAC: f32 = 0.1;

/// From this harmonic on, two waves are always faded.
const INTERPOLATION_MAX_BAND: usize = 8;

/// Fills `pcm` with the sound of the frame `cur` after `prev_enh`, both with
/// their sharpened spectrum.
///
/// `cur` gets the phases and the noise that the next frame needs. The frame
/// with fewer harmonics gets silent ones.
pub(crate) fn synthesize_speech(
    pcm: &mut [f32; FRAME_SAMPLES],
    cur: &mut MbeParams,
    prev_enh: &mut MbeParams,
    tuning: &crate::SynthesisTuning,
) {
    *pcm = [0.0_f32; FRAME_SAMPLES];

    let cw0 = cur.w0;
    let pw0 = prev_enh.w0;

    let noise_buffer = unvoiced_fft::make_noise_buffer(cur);

    let maxl = extend_bands(cur, prev_enh);

    let num_uv: usize = (1..=cur.l)
        .filter(|&l| !cur.vl.get(l).copied().unwrap_or(true))
        .count();

    update_phases(
        cur,
        prev_enh,
        cw0,
        pw0,
        num_uv,
        &noise_buffer,
        tuning.phase_jitter,
    );

    for l in 1..=maxl {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 56 is exact in f32"
        )]
        let l_f32 = l as f32;
        let cw0l = cw0 * l_f32;
        let pw0l = pw0 * l_f32;

        let cur_voiced = cur.vl.get(l).copied().unwrap_or(true);
        let prev_voiced = prev_enh.vl.get(l).copied().unwrap_or(true);

        if !cur_voiced && !prev_voiced {
            continue;
        }

        let prev_ml = prev_enh.ml.get(l).copied().unwrap_or(0.0);
        let cur_ml = cur.ml.get(l).copied().unwrap_or(0.0);
        let prev_phi = prev_enh.phi_l.get(l).copied().unwrap_or(0.0);
        let cur_phi = cur.phi_l.get(l).copied().unwrap_or(0.0);

        let stable_pitch = (cw0 - pw0).abs() < (STABLE_PITCH_FRAC * cw0);
        let use_interpolation =
            l < INTERPOLATION_MAX_BAND && cur_voiced && prev_voiced && stable_pitch;

        if use_interpolation {
            synth_interpolated(
                pcm, l_f32, pw0l, cw0, pw0, prev_ml, cur_ml, prev_phi, cur_phi,
            );
        } else if prev_voiced && cur_voiced {
            synth_voiced_overlap(pcm, prev_ml, cur_ml, prev_phi, cur_phi, pw0l, cw0l);
        } else if prev_voiced {
            synth_voiced_only_prev(pcm, prev_ml, prev_phi, pw0l);
        } else {
            synth_voiced_only_cur(pcm, cur_ml, cur_phi, cw0l);
        }
    }

    unvoiced_fft::synthesize_unvoiced(pcm, cur, prev_enh, &noise_buffer, tuning.unvoiced_gain);

    for sample in pcm.iter_mut() {
        *sample = sample.clamp(-SOFT_CLIP_FLOAT, SOFT_CLIP_FLOAT);
    }
}

/// Gives the frame with fewer harmonics silent ones, so that both have the same
/// number (equations 128 and 129). Returns the number.
fn extend_bands(cur: &mut MbeParams, prev_enh: &mut MbeParams) -> usize {
    if cur.l > prev_enh.l {
        for l in (prev_enh.l + 1)..=cur.l {
            if let Some(slot) = prev_enh.ml.get_mut(l) {
                *slot = 0.0;
            }
            if let Some(slot) = prev_enh.vl.get_mut(l) {
                *slot = true;
            }
        }
        cur.l
    } else {
        for l in (cur.l + 1)..=prev_enh.l {
            if let Some(slot) = cur.ml.get_mut(l) {
                *slot = 0.0;
            }
            if let Some(slot) = cur.vl.get_mut(l) {
                *slot = true;
            }
        }
        prev_enh.l
    }
}

/// Computes the phases at the end of the frame.
///
/// `psi_l` moves on by the mean of the two pitches. `phi_l` is the same for the
/// first quarter of the harmonics. For the others a random angle is added, less
/// of it the more harmonics are voiced (algorithm 140).
fn update_phases(
    cur: &mut MbeParams,
    prev_enh: &mut MbeParams,
    cw0: f32,
    pw0: f32,
    num_uv: usize,
    noise_buffer: &[f32; unvoiced_fft::FFT_SIZE],
    phase_jitter: f32,
) {
    let two_pi = std::f32::consts::TAU;

    for l in 1..=56 {
        // Between 0 and 2π, so that the number does not grow with every frame.
        let prev_psi_raw = prev_enh.psi_l.get(l).copied().unwrap_or(0.0);
        let mut prev_psi = prev_psi_raw % two_pi;
        if prev_psi < 0.0 {
            prev_psi += two_pi;
        }
        if let Some(slot) = prev_enh.psi_l.get_mut(l) {
            *slot = prev_psi;
        }

        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 160 is exact in f32"
        )]
        let half_phase = (pw0 + cw0) * (l as f32 * FRAME_SAMPLES as f32 / 2.0);
        let psi = prev_psi + half_phase;
        if let Some(slot) = cur.psi_l.get_mut(l) {
            *slot = psi;
        }

        let phi = if l <= cur.l / 4 {
            psi
        } else if cur.l > 0 {
            let noise = noise_buffer.get(l).copied().unwrap_or(0.0);
            let pl = noise.mul_add(NOISE_PHASE_SCALE, -std::f32::consts::PI);
            #[expect(
                clippy::cast_precision_loss,
                reason = "a number up to 56 is exact in f32"
            )]
            let scale = (num_uv as f32 / cur.l as f32) * phase_jitter;
            scale.mul_add(pl, psi)
        } else {
            psi
        };
        if let Some(slot) = cur.phi_l.get_mut(l) {
            *slot = phi;
        }
    }
}

/// The phase at the start of the frame, of a wave that has `cur_phi` at its
/// end.
#[expect(clippy::cast_precision_loss, reason = "160 is exact in f32")]
fn current_oscillator_phi_0(cw0l: f32, cur_phi: f32) -> f32 {
    (FRAME_SAMPLES as f32).mul_add(-cw0l, cur_phi)
}

/// A harmonic that is voiced in both frames: one wave fades out, the other in.
fn synth_voiced_overlap(
    pcm: &mut [f32; FRAME_SAMPLES],
    prev_ml: f32,
    cur_ml: f32,
    prev_phi: f32,
    cur_phi: f32,
    pw0l: f32,
    cw0l: f32,
) {
    let mut prev_osc = CosOscillator::new(prev_phi, pw0l);
    let mut cur_osc = CosOscillator::new(current_oscillator_phi_0(cw0l, cur_phi), cw0l);

    for n in 0..FRAME_SAMPLES {
        let ws_prev = tables::WS.get(n + FRAME_SAMPLES).copied().unwrap_or(0.0);
        let ws_cur = tables::WS.get(n).copied().unwrap_or(0.0);
        let c1 = ws_prev * prev_ml * prev_osc.tick();
        let c2 = ws_cur * cur_ml * cur_osc.tick();
        if let Some(sample) = pcm.get_mut(n) {
            *sample += c1 + c2;
        }
    }
}

/// A harmonic that was voiced only in the frame before: its wave fades out.
fn synth_voiced_only_prev(pcm: &mut [f32; FRAME_SAMPLES], prev_ml: f32, prev_phi: f32, pw0l: f32) {
    let mut prev_osc = CosOscillator::new(prev_phi, pw0l);
    for n in 0..FRAME_SAMPLES {
        let ws_prev = tables::WS.get(n + FRAME_SAMPLES).copied().unwrap_or(0.0);
        let c = ws_prev * prev_ml * prev_osc.tick();
        if let Some(sample) = pcm.get_mut(n) {
            *sample += c;
        }
    }
}

/// A harmonic that is voiced only in this frame: its wave fades in.
fn synth_voiced_only_cur(pcm: &mut [f32; FRAME_SAMPLES], cur_ml: f32, cur_phi: f32, cw0l: f32) {
    let mut cur_osc = CosOscillator::new(current_oscillator_phi_0(cw0l, cur_phi), cw0l);
    for n in 0..FRAME_SAMPLES {
        let ws_cur = tables::WS.get(n).copied().unwrap_or(0.0);
        let c = ws_cur * cur_ml * cur_osc.tick();
        if let Some(sample) = pcm.get_mut(n) {
            *sample += c;
        }
    }
}

/// A harmonic that is voiced in both frames, with nearly the same pitch: a
/// single wave (algorithms 134 to 138). Its frequency and its amplitude move
/// evenly from one frame to the next.
#[expect(
    clippy::too_many_arguments,
    reason = "the values of both frames, for the innermost loop"
)]
fn synth_interpolated(
    pcm: &mut [f32; FRAME_SAMPLES],
    l_f32: f32,
    pw0l: f32,
    cw0: f32,
    pw0: f32,
    prev_ml: f32,
    cur_ml: f32,
    prev_phi: f32,
    cur_phi: f32,
) {
    #[expect(clippy::cast_precision_loss, reason = "160 is exact in f32")]
    let n_f = FRAME_SAMPLES as f32;
    let two_pi = std::f32::consts::TAU;
    let pi = std::f32::consts::PI;

    // 137: how far the phase at the end is from the one that the pitch gives.
    let deltaphil = (pw0 + cw0).mul_add(-(l_f32 * n_f / 2.0), cur_phi - prev_phi);

    // 138: the same for each sample, the short way round.
    let wrapped = two_pi.mul_add(-((deltaphil + pi) / two_pi).floor(), deltaphil);
    let deltawl = wrapped / n_f;

    let amp_step = (cur_ml - prev_ml) / n_f;
    let dw_quadratic_coeff = (cw0 - pw0) * l_f32 / (2.0 * n_f);
    let lin_coeff = pw0l + deltawl;

    for n in 0..FRAME_SAMPLES {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number below 160 is exact in f32"
        )]
        let n_f32 = n as f32;
        // 136.
        let theta = dw_quadratic_coeff.mul_add(n_f32 * n_f32, lin_coeff.mul_add(n_f32, prev_phi));
        // 135.
        let aln = amp_step.mul_add(n_f32, prev_ml);
        // 134.
        if let Some(sample) = pcm.get_mut(n) {
            let harmonic_sample = 2.0 * aln * theta.cos();
            *sample += harmonic_sample;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MbeParams;

    /// Sets the amplitude, the voicing and the phase of all harmonics.
    fn fill_harmonics(p: &mut MbeParams, ml: f32, voiced: fn(usize) -> bool, phi: Option<f32>) {
        let l = p.l;
        for slot in p.ml.iter_mut().skip(1).take(l) {
            *slot = ml;
        }
        for (idx, slot) in p.vl.iter_mut().enumerate().skip(1).take(l) {
            *slot = voiced(idx);
        }
        if let Some(phi) = phi {
            for slot in p.phi_l.iter_mut().skip(1).take(l) {
                *slot = phi;
            }
        }
    }

    #[test]
    fn silence_params_produce_silence() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];
        let mut cur = MbeParams::new();
        let mut prev = MbeParams::new();

        cur.l = 12;
        cur.w0 = 0.04;
        prev.l = 12;
        prev.w0 = 0.04;
        cur.noise_seed = 100.0;

        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        for (n, sample) in pcm.iter().enumerate() {
            assert!(
                sample.abs() < 0.1,
                "sample {n} should be near-zero for silence params, got {sample}"
            );
        }
    }

    #[test]
    fn deterministic_output() {
        let make_params = || {
            let mut p = MbeParams::new();
            p.l = 12;
            p.w0 = 0.04;
            p.noise_seed = 100.0;
            fill_harmonics(&mut p, 1.0, |l| l <= 8, None);
            p
        };

        let mut pcm1 = [0.0_f32; FRAME_SAMPLES];
        let mut cur1 = make_params();
        let mut prev1 = make_params();
        synthesize_speech(
            &mut pcm1,
            &mut cur1,
            &mut prev1,
            &crate::SynthesisTuning::PARITY,
        );

        let mut pcm2 = [0.0_f32; FRAME_SAMPLES];
        let mut cur2 = make_params();
        let mut prev2 = make_params();
        synthesize_speech(
            &mut pcm2,
            &mut cur2,
            &mut prev2,
            &crate::SynthesisTuning::PARITY,
        );

        for n in 0..FRAME_SAMPLES {
            let s1 = pcm1.get(n).copied().unwrap_or(f32::NAN);
            let s2 = pcm2.get(n).copied().unwrap_or(f32::NAN);
            assert_eq!(s1.to_bits(), s2.to_bits(), "sample {n}: {s1} vs {s2}");
        }
    }

    #[test]
    fn single_voiced_band_produces_cosine() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];

        let mut cur = MbeParams::new();
        cur.l = 1;
        cur.w0 = 0.04;
        cur.ml[1] = 1.0;
        cur.vl[1] = true;
        cur.noise_seed = 100.0;

        let mut prev = MbeParams::new();
        prev.l = 1;
        prev.w0 = 0.04;
        prev.ml[1] = 1.0;
        prev.vl[1] = true;

        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        let energy: f32 = pcm.iter().map(|s| s * s).sum();
        assert!(energy > 0.1, "energy={energy}");

        let has_pos = pcm.iter().any(|s| *s > 0.01);
        let has_neg = pcm.iter().any(|s| *s < -0.01);
        assert!(has_pos && has_neg);
    }

    #[test]
    fn unvoiced_band_produces_noise() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];

        let mut cur = MbeParams::new();
        cur.l = 10;
        cur.w0 = 0.03;
        cur.noise_seed = 100.0;
        fill_harmonics(&mut cur, 1.0, |_| false, None);

        let mut prev = MbeParams::new();
        prev.l = 10;
        prev.w0 = 0.03;
        fill_harmonics(&mut prev, 1.0, |_| false, None);

        // The noise fades in during the first frame.
        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );
        prev.clone_from(&cur);
        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        let energy: f32 = pcm.iter().map(|s| s * s).sum();
        assert!(energy > 0.001, "unvoiced output energy: {energy}");
    }

    #[test]
    fn phase_updated_during_synthesis() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];

        let mut cur = MbeParams::new();
        cur.l = 5;
        cur.w0 = 0.04;
        cur.noise_seed = 100.0;
        fill_harmonics(&mut cur, 1.0, |_| true, None);

        let mut prev = MbeParams::new();
        prev.l = 5;
        prev.w0 = 0.04;

        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        let psi_after = cur.psi_l.get(1).copied().unwrap_or(0.0);
        assert!(psi_after != 0.0, "PSI should advance: got {psi_after}");
    }

    #[test]
    fn band_extension_cur_longer() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];

        let mut cur = MbeParams::new();
        cur.l = 15;
        cur.w0 = 0.03;
        cur.noise_seed = 100.0;
        fill_harmonics(&mut cur, 0.5, |_| true, None);

        let mut prev = MbeParams::new();
        prev.l = 10;
        prev.w0 = 0.04;
        fill_harmonics(&mut prev, 0.5, |_| true, None);

        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        for l in 11..=15 {
            let ml = prev.ml.get(l).copied().unwrap_or(f32::NAN);
            assert!(ml == 0.0, "extended band {l}: {ml}");
        }
    }

    #[test]
    fn soft_clipping_bounds_output() {
        let mut pcm = [0.0_f32; FRAME_SAMPLES];

        let mut cur = MbeParams::new();
        cur.l = 50;
        cur.w0 = 0.02;
        cur.noise_seed = 100.0;
        fill_harmonics(&mut cur, 1000.0, |_| true, Some(0.0));

        let mut prev = MbeParams::new();
        prev.l = 50;
        prev.w0 = 0.02;
        fill_harmonics(&mut prev, 1000.0, |_| true, Some(0.0));

        synthesize_speech(
            &mut pcm,
            &mut cur,
            &mut prev,
            &crate::SynthesisTuning::PARITY,
        );

        for (n, &s) in pcm.iter().enumerate() {
            assert!(
                s.abs() <= SOFT_CLIP_FLOAT + 1e-3,
                "sample {n} = {s} exceeds soft clip {SOFT_CLIP_FLOAT}"
            );
        }
    }
}
