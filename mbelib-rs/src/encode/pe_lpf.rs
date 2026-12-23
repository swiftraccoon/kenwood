// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder/pe_lpf.cc)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The low-pass filter in front of the pitch search, from `pe_lpf()` in OP25's
//! `imbe_vocoder`.
//!
//! It passes everything below 1 kHz; at 1.4 kHz half of the amplitude is left.

use crate::encode::state::PE_LPF_ORD;

/// The coefficients of OP25, integers in steps of 1/32768. They are symmetric,
/// so the filter delays all frequencies by the same ten samples.
const LPF_COEF: [f32; PE_LPF_ORD] = [
    -94.0 / 32768.0,
    -92.0 / 32768.0,
    185.0 / 32768.0,
    543.0 / 32768.0,
    288.0 / 32768.0,
    -883.0 / 32768.0,
    -1834.0 / 32768.0,
    -495.0 / 32768.0,
    3891.0 / 32768.0,
    9141.0 / 32768.0,
    11512.0 / 32768.0,
    9141.0 / 32768.0,
    3891.0 / 32768.0,
    -495.0 / 32768.0,
    -1834.0 / 32768.0,
    -883.0 / 32768.0,
    288.0 / 32768.0,
    543.0 / 32768.0,
    185.0 / 32768.0,
    -92.0 / 32768.0,
    -94.0 / 32768.0,
];

/// Filters `sigin` into `sigout`. `mem` holds the last 21 inputs and is zero at
/// the start of a transmission.
pub(crate) fn pe_lpf(sigin: &[f32], sigout: &mut [f32], mem: &mut [f32; PE_LPF_ORD]) {
    for (&x, y) in sigin.iter().zip(sigout.iter_mut()) {
        mem.copy_within(1..PE_LPF_ORD, 0);
        if let Some(last) = mem.last_mut() {
            *last = x;
        }
        let mut sum = 0.0_f32;
        for (&m, &c) in mem.iter().zip(LPF_COEF.iter()) {
            let tap_contribution = m * c;
            sum += tap_contribution;
        }
        *y = sum;
    }
}

#[cfg(test)]
mod tests {
    use super::{LPF_COEF, pe_lpf};
    use crate::encode::state::PE_LPF_ORD;

    #[test]
    fn coefficients_are_symmetric() {
        for (i, (left, right)) in LPF_COEF
            .iter()
            .zip(LPF_COEF.iter().rev())
            .take(PE_LPF_ORD / 2)
            .enumerate()
        {
            assert!(
                (left - right).abs() < 1e-9,
                "asymmetry at tap {i}: {left} vs {right}",
            );
        }
    }

    /// A constant input comes out multiplied by the sum of the coefficients,
    /// 1.0013.
    #[test]
    fn dc_gain_matches_coefficient_sum() {
        let input = [1.0_f32; 200];
        let mut output = [0.0_f32; 200];
        let mut mem = [0.0_f32; PE_LPF_ORD];
        pe_lpf(&input, &mut output, &mut mem);
        let expected_gain: f32 = LPF_COEF.iter().sum();
        let measured = output[100];
        assert!(
            (measured - expected_gain).abs() < 1e-5,
            "DC gain {measured} vs expected {expected_gain}",
        );
    }

    #[test]
    fn impulse_response_matches_coefficients() {
        let mut input = [0.0_f32; PE_LPF_ORD + 4];
        input[0] = 1.0;
        let mut output = [0.0_f32; PE_LPF_ORD + 4];
        let mut mem = [0.0_f32; PE_LPF_ORD];
        pe_lpf(&input, &mut output, &mut mem);
        // The newest sample meets the last coefficient, so they come out in reverse
        // order.
        for (k, (&out, &expected)) in output.iter().zip(LPF_COEF.iter().rev()).enumerate() {
            assert!(
                (out - expected).abs() < 1e-9,
                "impulse mismatch at k={k}: {out} vs {expected}",
            );
        }
    }
}
