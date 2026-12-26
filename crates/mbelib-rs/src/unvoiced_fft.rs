// SPDX-FileCopyrightText: 2025 arancormonk (mbelib-neo)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Makes the noise of all unvoiced harmonics of a frame at once (algorithms 117
//! to 126 of JMBE).
//!
//! 1. The noise of a random generator, 256 values, goes through a window into a
//!    Fourier transform. 96 of the values are the last ones of the frame
//!    before.
//! 2. In the spectrum, the bins of each unvoiced harmonic, half the pitch to
//!    either side, get the amplitude of the harmonic. Those of voiced harmonics
//!    become 0.
//! 3. The noise that comes back from the transform is faded with that of the
//!    frame before, and added to the 160 samples of the frame.
//!
//! A port of `mbe_unvoiced_fft.c` in arancormonk/mbelib-neo (GPL-2.0-or-later).

use std::cell::RefCell;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::params::MbeParams;

/// Length of the Fourier transform.
pub(crate) const FFT_SIZE: usize = 256;

/// Bins of its spectrum.
const FFT_BINS: usize = FFT_SIZE / 2 + 1;

/// Samples in a frame, 20 ms at 8 kHz.
const FRAME_LEN: usize = 160;

/// Values of the generator that two frames share.
const NOISE_OVERLAP: usize = 96;

/// The generator gives `x = (171 * x + 11213) % 53125`.
const LCG_A: u32 = 171;
/// See [`LCG_A`].
const LCG_B: u32 = 11213;
/// See [`LCG_A`]. The values repeat after this many.
const LCG_M: u32 = 53125;
/// The first value.
const LCG_DEFAULT_SEED: f32 = 3147.0;

/// Factor for the amplitudes (algorithm 120).
const UNVOICED_SCALE_COEFF: f32 = 146.176_96;

/// Bins for each radian per sample.
#[expect(clippy::cast_precision_loss, reason = "256 is exact in f32")]
const BIN_FREQ_MULT: f32 = (FFT_SIZE as f32) / (2.0 * std::f32::consts::PI);

/// The window, from 105 samples before the middle to 105 after it. It rises and
/// falls in 50 steps.
#[rustfmt::skip]
static SYNTHESIS_WINDOW: [f32; 211] = [
    0.000, 0.020, 0.040, 0.060, 0.080, 0.100, 0.120, 0.140, 0.160, 0.180,
    0.200, 0.220, 0.240, 0.260, 0.280, 0.300, 0.320, 0.340, 0.360, 0.380,
    0.400, 0.420, 0.440, 0.460, 0.480, 0.500, 0.520, 0.540, 0.560, 0.580,
    0.600, 0.620, 0.640, 0.660, 0.680, 0.700, 0.720, 0.740, 0.760, 0.780,
    0.800, 0.820, 0.840, 0.860, 0.880, 0.900, 0.920, 0.940, 0.960, 0.980,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000, 1.000,
    1.000,
    0.980, 0.960, 0.940, 0.920, 0.900, 0.880, 0.860, 0.840, 0.820, 0.800,
    0.780, 0.760, 0.740, 0.720, 0.700, 0.680, 0.660, 0.640, 0.620, 0.600,
    0.580, 0.560, 0.540, 0.520, 0.500, 0.480, 0.460, 0.440, 0.420, 0.400,
    0.380, 0.360, 0.340, 0.320, 0.300, 0.280, 0.260, 0.240, 0.220, 0.200,
    0.180, 0.160, 0.140, 0.120, 0.100, 0.080, 0.060, 0.040, 0.020, 0.000,
];

/// The window, `n` samples from the middle, and 0 outside of it.
fn synthesis_window(n: i32) -> f32 {
    if !(-105..=105).contains(&n) {
        return 0.0;
    }
    #[expect(clippy::cast_sign_loss, reason = "a number from 0 to 210")]
    let idx = (n + 105) as usize;
    SYNTHESIS_WINDOW.get(idx).copied().unwrap_or(0.0)
}

/// The transforms, their memory and the windows. Nothing here belongs to a
/// transmission, so all decoders of a thread share it.
struct FftPlan {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    /// The noise behind the window.
    fft_in: Vec<f32>,
    /// Its spectrum.
    fft_spec: Vec<Complex<f32>>,
    /// The noise of the unvoiced harmonics.
    fft_out: Vec<f32>,
    /// Memory for the transform.
    fwd_scratch: Vec<Complex<f32>>,
    /// Memory for the inverse transform.
    inv_scratch: Vec<Complex<f32>>,
    /// The window with its middle at sample 128.
    fft_window: [f32; FFT_SIZE],
    /// How the noise of the frame before fades out.
    wola_w_prev: [f32; FRAME_LEN],
    /// How the noise of this frame fades in.
    wola_w_curr: [f32; FRAME_LEN],
    /// The sum of the squares of both, by which the faded noise is divided.
    wola_denom: [f32; FRAME_LEN],
}

impl FftPlan {
    fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(FFT_SIZE);
        let inverse = planner.plan_fft_inverse(FFT_SIZE);

        let fft_in = forward.make_input_vec();
        let fft_spec = forward.make_output_vec();
        let fft_out = inverse.make_output_vec();
        let fwd_scratch = forward.make_scratch_vec();
        let inv_scratch = inverse.make_scratch_vec();

        let mut fft_window = [0.0_f32; FFT_SIZE];
        for (i, slot) in fft_window.iter_mut().enumerate() {
            #[expect(
                clippy::cast_possible_wrap,
                clippy::cast_possible_truncation,
                reason = "a number below 256"
            )]
            let win_idx = (i as i32) - 128;
            *slot = synthesis_window(win_idx);
        }

        let mut wola_w_prev = [0.0_f32; FRAME_LEN];
        let mut wola_w_curr = [0.0_f32; FRAME_LEN];
        let mut wola_denom = [0.0_f32; FRAME_LEN];
        #[expect(
            clippy::cast_possible_wrap,
            clippy::cast_possible_truncation,
            reason = "it is 160"
        )]
        let frame_len_i32 = FRAME_LEN as i32;
        for (n, ((wp, wc), wd)) in wola_w_prev
            .iter_mut()
            .zip(wola_w_curr.iter_mut())
            .zip(wola_denom.iter_mut())
            .enumerate()
        {
            #[expect(
                clippy::cast_possible_wrap,
                clippy::cast_possible_truncation,
                reason = "a number below 160"
            )]
            let n_i32 = n as i32;
            let w_prev = synthesis_window(n_i32);
            let w_curr = synthesis_window(n_i32 - frame_len_i32);
            *wp = w_prev;
            *wc = w_curr;
            *wd = w_prev.mul_add(w_prev, w_curr * w_curr);
        }

        Self {
            forward,
            inverse,
            fft_in,
            fft_spec,
            fft_out,
            fwd_scratch,
            inv_scratch,
            fft_window,
            wola_w_prev,
            wola_w_curr,
            wola_denom,
        }
    }
}

thread_local! {
    static FFT_PLAN: RefCell<FftPlan> = RefCell::new(FftPlan::new());
}

/// Fills `buffer` with the next noise. The first frame of a transmission gets
/// silence.
///
/// The first 96 values are the last ones of the frame before.
fn generate_noise_with_overlap(buffer: &mut [f32; FFT_SIZE], params: &mut MbeParams) {
    if params.noise_seed < 0.0 {
        buffer.fill(0.0);
        params.noise_overlap.fill(0.0);
        params.noise_seed = LCG_DEFAULT_SEED;
        return;
    }

    buffer[..NOISE_OVERLAP].copy_from_slice(&params.noise_overlap);

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number below 53125"
    )]
    let mut state = (params.noise_seed as u32) % LCG_M;
    for sample in &mut buffer[NOISE_OVERLAP..] {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number below 53125 is exact in f32"
        )]
        {
            *sample = state as f32;
        }
        state = (LCG_A.wrapping_mul(state).wrapping_add(LCG_B)) % LCG_M;
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a number below 53125 is exact in f32"
    )]
    {
        params.noise_seed = state as f32;
    }

    params
        .noise_overlap
        .copy_from_slice(&buffer[FFT_SIZE - NOISE_OVERLAP..]);
}

/// Adds the noise of all unvoiced harmonics to `output`.
///
/// `noise_buffer` comes from [`make_noise_buffer`], because the phases of the
/// voiced harmonics use it, too. `unvoiced_gain` is a factor for the noise, 1.0
/// in mbelib-neo.
pub(crate) fn synthesize_unvoiced(
    output: &mut [f32; FRAME_LEN],
    cur: &mut MbeParams,
    prev: &MbeParams,
    noise_buffer: &[f32; FFT_SIZE],
    unvoiced_gain: f32,
) {
    FFT_PLAN.with_borrow_mut(|plan| {
        synthesize_unvoiced_with_plan(plan, output, cur, prev, noise_buffer, unvoiced_gain);
    });
}

/// The noise for this frame.
pub(crate) fn make_noise_buffer(cur: &mut MbeParams) -> [f32; FFT_SIZE] {
    let mut buffer = [0.0_f32; FFT_SIZE];
    generate_noise_with_overlap(&mut buffer, cur);
    buffer
}

/// Sets the factor for each bin, so that the bins of an unvoiced harmonic have
/// its amplitude in the mean. The bins of voiced harmonics keep the 0.
fn compute_unvoiced_band_scalors(
    bin_scalor: &mut [f32; FFT_BINS],
    fft_spec: &[Complex<f32>],
    cur: &MbeParams,
    big_l: usize,
    w0: f32,
    unvoiced_gain: f32,
) {
    let mult = BIN_FREQ_MULT * w0;
    for l in 1..=big_l.min(56) {
        if cur.vl.get(l).copied().unwrap_or(true) {
            continue;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 56 is exact in f32"
        )]
        let l_f = l as f32;
        let a = ((l_f - 0.5) * mult).ceil();
        let b = ((l_f + 0.5) * mult).ceil();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number that is not negative"
        )]
        let a_min = (a.max(0.0) as usize).min(FFT_BINS - 1);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number that is not negative"
        )]
        let b_max = (b.max(0.0) as usize).min(FFT_BINS - 1);
        if b_max <= a_min {
            continue;
        }

        let mut numerator = 0.0_f32;
        for bin_idx in a_min..b_max {
            let bin = fft_spec.get(bin_idx).copied().unwrap_or_default();
            numerator = bin.re.mul_add(bin.re, numerator);
            numerator = bin.im.mul_add(bin.im, numerator);
        }

        if numerator <= 1e-10 {
            continue;
        }

        let bin_count = b_max - a_min;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 128 is exact in f32"
        )]
        let denom = bin_count as f32;
        let ml = cur.ml.get(l).copied().unwrap_or(0.0);
        let scalor = (UNVOICED_SCALE_COEFF * unvoiced_gain) * ml / (numerator / denom).sqrt();

        for slot in bin_scalor.get_mut(a_min..b_max).into_iter().flatten() {
            *slot = scalor;
        }
    }
}

fn synthesize_unvoiced_with_plan(
    plan: &mut FftPlan,
    output: &mut [f32; FRAME_LEN],
    cur: &mut MbeParams,
    prev: &MbeParams,
    noise_buffer: &[f32; FFT_SIZE],
    unvoiced_gain: f32,
) {
    let big_l = cur.l;
    let w0 = cur.w0;

    for (i, dst) in plan.fft_in.iter_mut().enumerate() {
        let src = noise_buffer.get(i).copied().unwrap_or(0.0);
        let win = plan.fft_window.get(i).copied().unwrap_or(0.0);
        *dst = src * win;
    }

    let _ = plan.forward.process_with_scratch(
        &mut plan.fft_in,
        &mut plan.fft_spec,
        &mut plan.fwd_scratch,
    );

    let mut bin_scalor = [0.0_f32; FFT_BINS];
    compute_unvoiced_band_scalors(
        &mut bin_scalor,
        &plan.fft_spec,
        cur,
        big_l,
        w0,
        unvoiced_gain,
    );

    for (bin, &scale) in plan.fft_spec.iter_mut().zip(bin_scalor.iter()) {
        bin.re *= scale;
        bin.im *= scale;
    }

    let _ = plan.inverse.process_with_scratch(
        &mut plan.fft_spec,
        &mut plan.fft_out,
        &mut plan.inv_scratch,
    );

    // `realfft` does not divide by the length of the transform.
    #[expect(clippy::cast_precision_loss, reason = "256 is exact in f32")]
    let inv_n = 1.0_f32 / FFT_SIZE as f32;
    for sample in &mut plan.fft_out {
        *sample *= inv_n;
    }

    // The middle of the noise of this frame is at the end of the frame, that of the
    // frame before at its start.
    for n in 0..FRAME_LEN {
        let mut prev_sample = 0.0_f32;
        let mut curr_sample = 0.0_f32;

        let prev_idx = n + 128;
        if prev_idx < FFT_SIZE {
            prev_sample = prev.previous_uw.get(prev_idx).copied().unwrap_or(0.0);
        }

        if n >= 32 {
            let curr_idx = n - 32;
            if curr_idx < FFT_SIZE {
                curr_sample = plan.fft_out.get(curr_idx).copied().unwrap_or(0.0);
            }
        }

        let denom = plan.wola_denom.get(n).copied().unwrap_or(0.0);
        if denom > 1e-10 {
            let w_prev = plan.wola_w_prev.get(n).copied().unwrap_or(0.0);
            let w_curr = plan.wola_w_curr.get(n).copied().unwrap_or(0.0);
            let combined = w_prev.mul_add(prev_sample, w_curr * curr_sample) / denom;
            if let Some(slot) = output.get_mut(n) {
                *slot += combined;
            }
        }
    }

    cur.previous_uw.copy_from_slice(&plan.fft_out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesis_window_properties() {
        for n in -105..=105 {
            let w = synthesis_window(n);
            assert!((0.0..=1.0).contains(&w), "window({n}) = {w} out of range");
            let neg = synthesis_window(-n);
            assert!((w - neg).abs() < 1e-5, "asymmetry at n={n}: {w} vs {neg}");
        }
        assert!(synthesis_window(-106).abs() < 1e-9);
        assert!(synthesis_window(106).abs() < 1e-9);
        assert!((synthesis_window(0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lcg_cold_start_then_active() {
        let mut params = MbeParams::new();
        assert!(
            (params.noise_seed - (-1.0)).abs() < 1e-9,
            "default seed should be cold-start"
        );

        let mut buf = [0.0_f32; FFT_SIZE];
        generate_noise_with_overlap(&mut buf, &mut params);
        assert!(
            buf.iter().all(|&x| x.abs() < 1e-9),
            "cold start should be silent"
        );
        assert!((params.noise_seed - LCG_DEFAULT_SEED).abs() < 1e-9);

        generate_noise_with_overlap(&mut buf, &mut params);
        let nonzero = buf.iter().filter(|&&x| x.abs() > 1e-9).count();
        assert!(nonzero > FFT_SIZE / 2, "expected mostly nonzero noise");
    }

    #[test]
    fn lcg_deterministic() {
        let mut p1 = MbeParams::new();
        let mut p2 = MbeParams::new();
        p1.noise_seed = 12345.0;
        p2.noise_seed = 12345.0;

        let mut b1 = [0.0_f32; FFT_SIZE];
        let mut b2 = [0.0_f32; FFT_SIZE];
        generate_noise_with_overlap(&mut b1, &mut p1);
        generate_noise_with_overlap(&mut b2, &mut p2);

        for (i, (&a, &b)) in b1.iter().zip(b2.iter()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "sample {i}: {a} vs {b}");
        }
    }

    #[test]
    fn fft_plan_construction() {
        FFT_PLAN.with_borrow(|plan| {
            assert_eq!(plan.fft_in.len(), FFT_SIZE);
            assert_eq!(plan.fft_spec.len(), FFT_BINS);
            assert_eq!(plan.fft_out.len(), FFT_SIZE);
        });
    }

    #[test]
    fn all_voiced_produces_no_unvoiced_contribution() {
        let mut cur = MbeParams::new();
        let prev = MbeParams::new();
        cur.l = 20;
        cur.w0 = 0.05;
        cur.noise_seed = 100.0;
        let l = cur.l;
        for slot in cur.vl.iter_mut().skip(1).take(l) {
            *slot = true;
        }
        for slot in cur.ml.iter_mut().skip(1).take(l) {
            *slot = 1.0;
        }

        let noise = make_noise_buffer(&mut cur);
        let mut output = [0.5_f32; FRAME_LEN];
        let baseline = output;
        synthesize_unvoiced(&mut output, &mut cur, &prev, &noise, 1.0);

        for (i, (&new, &orig)) in output.iter().zip(baseline.iter()).enumerate() {
            let diff = (new - orig).abs();
            assert!(diff < 0.1, "sample {i}: diff {diff} should be small");
        }
    }
}
