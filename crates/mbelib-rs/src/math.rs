// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! A fast cosine for the decoder.

/// Computes `cos(phi_0 + n * step)` for n = 0, 1, 2 and so on, without a cosine
/// for each value:
///
/// ```text
/// cos(phi + step) = cos(phi) * cos(step) - sin(phi) * sin(step)
/// sin(phi + step) = sin(phi) * cos(step) + cos(phi) * sin(step)
/// ```
///
/// The error grows with `n`. A test allows 1e-4 for the 160 samples of a frame.
///
/// The idea is from `mbe_fill_voiced_cos_block4` in arancormonk/mbelib-neo
/// (GPL-2.0-or-later).
pub(crate) struct CosOscillator {
    /// The cosine of the present angle.
    c: f32,
    /// Its sine.
    s: f32,
    c_step: f32,
    s_step: f32,
}

impl CosOscillator {
    /// Starts at the angle `phi_0`, in radians.
    #[inline]
    pub(crate) fn new(phi_0: f32, step: f32) -> Self {
        let (s, c) = phi_0.sin_cos();
        let (s_step, c_step) = step.sin_cos();
        Self {
            c,
            s,
            c_step,
            s_step,
        }
    }

    /// Returns the cosine of the present angle and goes on by one step.
    #[inline]
    pub(crate) fn tick(&mut self) -> f32 {
        let c = self.c;
        let c_next = c.mul_add(self.c_step, -self.s * self.s_step);
        let s_next = self.s.mul_add(self.c_step, c * self.s_step);
        self.c = c_next;
        self.s = s_next;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_cos_over_160_steps() {
        let phi_0 = 0.7_f32;
        let step = 0.05_f32;
        let mut osc = CosOscillator::new(phi_0, step);
        for n in 0..160 {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a number below 160 is exact in f32"
            )]
            let expected = (n as f32).mul_add(step, phi_0).cos();
            let got = osc.tick();
            let err = (got - expected).abs();
            assert!(
                err < 1e-4,
                "step {n}: expected {expected}, got {got}, err {err}"
            );
        }
    }

    #[test]
    fn zero_step_constant_output() {
        let phi_0 = 1.234_f32;
        let mut osc = CosOscillator::new(phi_0, 0.0);
        let initial = osc.tick();
        for _ in 0..10 {
            let got = osc.tick();
            assert!(
                (got - initial).abs() < 1e-5,
                "expected {initial}, got {got}"
            );
        }
    }

    #[test]
    fn initial_tick_returns_cos_phi_0() {
        let phi_0 = 0.5_f32;
        let mut osc = CosOscillator::new(phi_0, 0.1);
        let got = osc.tick();
        let expected = phi_0.cos();
        assert!(
            (got - expected).abs() < 1e-7,
            "expected {expected}, got {got}"
        );
    }
}
