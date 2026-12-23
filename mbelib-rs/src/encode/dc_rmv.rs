// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder/dc_rmv.cc)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The filter that removes a constant offset from the sound, from `dc_rmv()` in
//! OP25's `imbe_vocoder`:
//!
//! ```text
//! y[n] = x[n] + state[n-1]
//! state[n] = 0.99005 * y[n] - x[n]
//! ```
//!
//! It weakens a wave of 13 Hz by 3 dB and passes speech unchanged.

/// OP25 has 0.98999 (`CNST_0_99_Q1_15`, 0x7EB8 / 32768).
const ALPHA: f32 = 0.990_05;

/// Filters `sigin` into `sigout`. `mem` is the state of the filter, which is
/// zero at the start of a transmission.
pub(crate) fn dc_rmv(sigin: &[f32], sigout: &mut [f32], mem: &mut f32) {
    let mut state = *mem;
    for (&x, y) in sigin.iter().zip(sigout.iter_mut()) {
        let sum = state + x;
        *y = sum;
        state = ALPHA.mul_add(sum, -x);
    }
    *mem = state;
}

#[cfg(test)]
mod tests {
    use super::dc_rmv;

    #[test]
    fn dc_input_decays_to_zero() {
        let input = [1.0_f32; 2000];
        let mut output = [0.0_f32; 2000];
        let mut mem = 0.0;
        dc_rmv(&input, &mut output, &mut mem);
        // 500 samples leave 0.7 % of the offset.
        let tail_max = output[1500..]
            .iter()
            .map(|&v| v.abs())
            .fold(0.0_f32, f32::max);
        assert!(
            tail_max < 0.01,
            "DC should decay to near-zero; tail_max={tail_max}",
        );
    }

    #[test]
    fn ac_input_passes_through() {
        let input: Vec<f32> = (0..1000)
            .map(|i| {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a number below 1000 is exact in f32"
                )]
                let t = i as f32;
                (t * 2.0 * std::f32::consts::PI * 500.0 / 8000.0).sin()
            })
            .collect();
        let mut output = vec![0.0_f32; 1000];
        let mut mem = 0.0;
        dc_rmv(&input, &mut output, &mut mem);
        let rms_in = rms(&input);
        let rms_out = rms(output.split_at(100).1); // skip transient
        let ratio = rms_out / rms_in;
        assert!(
            ratio > 0.95,
            "500 Hz sine should pass through; rms ratio = {ratio}",
        );
    }

    fn rms(xs: &[f32]) -> f32 {
        #[expect(clippy::cast_precision_loss, reason = "1000 is exact in f32")]
        let n = xs.len() as f32;
        (xs.iter().map(|x| x * x).sum::<f32>() / n).sqrt()
    }
}
