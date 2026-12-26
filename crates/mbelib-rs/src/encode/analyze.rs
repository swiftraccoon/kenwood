// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder/encode.cc)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The first step of the encoder: filters the sound and computes its spectrum.
//!
//! A port of the first part of `imbe_vocoder::encode()` in OP25.

use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

use super::stage::{SPECTRUM_BINS, Spectrum};
use crate::PcmFrame;
use crate::encode::dc_rmv::dc_rmv;
use crate::encode::pe_lpf::pe_lpf;
use crate::encode::state::{EncoderBuffers, FFT_LENGTH, FRAME, InputFilter, PITCH_EST_BUF_SIZE};
use crate::encode::window::WR_HALF;

/// The plan and the memory for the transform in [`analyze_frame`]. One can
/// serve several transmissions.
pub struct FftPlan {
    fft: std::sync::Arc<dyn realfft::RealToComplex<f32>>,
    /// Working memory of the transform.
    scratch: Vec<Complex<f32>>,
    input: [f32; FFT_LENGTH],
}

impl std::fmt::Debug for FftPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FftPlan")
            .field("fft_length", &FFT_LENGTH)
            .field("scratch_len", &self.scratch.len())
            .finish_non_exhaustive()
    }
}

impl FftPlan {
    /// Makes the plan and allocates the memory.
    #[must_use]
    pub fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_LENGTH);
        let scratch = fft.make_scratch_vec();
        Self {
            fft,
            scratch,
            input: [0.0; FFT_LENGTH],
        }
    }
}

impl Default for FftPlan {
    fn default() -> Self {
        Self::new()
    }
}

/// Adds a frame of sound to `bufs`, filters it and returns its spectrum.
///
/// The spectrum is that of 221 samples around the middle of the last 301.
/// Nothing is allocated.
#[must_use]
pub fn analyze_frame(snd: &PcmFrame, bufs: &mut EncoderBuffers, plan: &mut FftPlan) -> Spectrum {
    let mut output = [Complex::new(0.0, 0.0); SPECTRUM_BINS];
    analyze_kernel(snd.samples(), bufs, plan, &mut output);
    Spectrum(output)
}

pub(crate) fn analyze_kernel(
    snd: &[f32; FRAME],
    bufs: &mut EncoderBuffers,
    plan: &mut FftPlan,
    fft_out: &mut [Complex<f32>; SPECTRUM_BINS],
) {
    bufs.shift_pitch_history();

    let tail_start = PITCH_EST_BUF_SIZE - FRAME;
    let frame = snd;
    let (prefix, tail) = bufs.pitch_ref_buf.split_at_mut(tail_start);
    let _ = prefix; // keeping older history intact
    match bufs.input_filter {
        InputFilter::Reference => dc_rmv(frame, tail, &mut bufs.dc_rmv_mem),
        #[cfg(feature = "kenwood-tables")]
        InputFilter::Kenwood => crate::encode::kenwood::filter::biquad_df1_section(
            &crate::encode::kenwood::biquads::HIGH_PASS_33HZ,
            frame,
            tail,
            &mut bufs.kenwood_hpf_mem,
        ),
    }

    let dc_removed_tail = bufs.pitch_ref_buf.get(tail_start..).unwrap_or_default();
    let (_, est_tail) = bufs.pitch_est_buf.split_at_mut(tail_start);
    pe_lpf(dc_removed_tail, est_tail, &mut bufs.pe_lpf_mem);

    // The window covers 221 samples. The middle one becomes the first input of the
    // transform, the 110 behind it follow, and the 110 before it stand at the end,
    // with zeros between them. So the phases of the spectrum are those of the
    // middle sample.
    plan.input.fill(0.0);
    let real_buf = &mut plan.input;
    // [146..256] ← pitch_ref_buf[40..150] × WR_HALF[0..110]
    for i in 0..110 {
        let sig = *bufs.pitch_ref_buf.get(40 + i).unwrap_or(&0.0);
        let w = *WR_HALF.get(i).unwrap_or(&0.0);
        if let Some(slot) = real_buf.get_mut(146 + i) {
            *slot = sig * w;
        }
    }
    // [0] ← pitch_ref_buf[150], the middle, with weight 1
    if let Some(slot) = real_buf.get_mut(0) {
        *slot = *bufs.pitch_ref_buf.get(150).unwrap_or(&0.0);
    }
    // [1..111] ← pitch_ref_buf[151..261] × WR_HALF[109..=0] (descending)
    for i in 0..110 {
        let sig = *bufs.pitch_ref_buf.get(151 + i).unwrap_or(&0.0);
        let w = *WR_HALF.get(109 - i).unwrap_or(&0.0);
        if let Some(slot) = real_buf.get_mut(1 + i) {
            *slot = sig * w;
        }
    }

    // The transform fails only for buffers of a wrong length, which these are not.
    let result = plan
        .fft
        .process_with_scratch(real_buf, fft_out, &mut plan.scratch);
    if result.is_err() {
        for bin in fft_out.iter_mut() {
            *bin = Complex::new(0.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FFT_LENGTH, FRAME, FftPlan, analyze_kernel as analyze_frame};
    use crate::encode::state::EncoderBuffers;
    use realfft::num_complex::Complex;

    fn fresh_state() -> (EncoderBuffers, FftPlan, [Complex<f32>; 129]) {
        (
            EncoderBuffers::new(),
            FftPlan::new(),
            [Complex::new(0.0, 0.0); FFT_LENGTH / 2 + 1],
        )
    }

    #[test]
    fn silent_input_produces_zero_spectrum() {
        let (mut bufs, mut plan, mut fft_out) = fresh_state();
        let snd = [0.0_f32; FRAME];
        analyze_frame(&snd, &mut bufs, &mut plan, &mut fft_out);
        for bin in &fft_out {
            assert!(bin.norm() < 1e-9, "nonzero bin {bin} for silent input");
        }
    }

    #[test]
    fn sine_input_peaks_near_expected_bin() {
        let (mut bufs, mut plan, mut fft_out) = fresh_state();
        let freq_hz = 500.0_f32;
        let sample_rate = 8000.0_f32;
        // The first frames let the filters settle.
        for frame_idx in 0..5 {
            let snd: [f32; FRAME] = std::array::from_fn(|i| {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a number below 800 is exact in f32"
                )]
                let t = (frame_idx * FRAME + i) as f32;
                (t * 2.0 * std::f32::consts::PI * freq_hz / sample_rate).sin()
            });
            analyze_frame(&snd, &mut bufs, &mut plan, &mut fft_out);
        }

        // 500 Hz * 256 / 8000 Hz. The window spreads the wave to the bins beside it.
        let target = 16;
        let mut max_bin = 0;
        let mut max_mag = 0.0_f32;
        for (i, bin) in fft_out.iter().enumerate() {
            let m = bin.norm();
            if m > max_mag {
                max_mag = m;
                max_bin = i;
            }
        }
        let delta = (i64::try_from(max_bin).unwrap_or(0) - target).abs();
        assert!(
            delta <= 2,
            "peak at bin {max_bin}, expected near {target} (mag {max_mag})",
        );
    }
}
