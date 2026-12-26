// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The filter that uses a section of [`biquads`](super::biquads).

/// The last two inputs and the last two outputs of a section.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Biquad2State {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad2State {
    /// The state before the first sample: all zero.
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }
}

/// Filters `input` into `output` with the section `[b0, b1, b2, a1, a2]`, up to
/// the end of the shorter one. The next call goes on with `state`.
#[inline]
pub(crate) fn biquad_df1_section(
    coeffs: &[f32; 5],
    input: &[f32],
    output: &mut [f32],
    state: &mut Biquad2State,
) {
    let [b0, b1, b2, a1, a2] = *coeffs;
    let minus_a1 = -a1;
    let minus_a2 = -a2;
    for (i, y_slot) in output.iter_mut().enumerate() {
        let Some(&x0) = input.get(i) else {
            break;
        };
        let y0 = b0.mul_add(
            x0,
            b1.mul_add(
                state.x1,
                b2.mul_add(state.x2, minus_a1.mul_add(state.y1, minus_a2 * state.y2)),
            ),
        );
        state.x2 = state.x1;
        state.x1 = x0;
        state.y2 = state.y1;
        state.y1 = y0;
        *y_slot = y0;
    }
}

#[cfg(test)]
mod tests {
    use super::{Biquad2State, biquad_df1_section};
    use crate::encode::kenwood::biquads::HIGH_PASS_33HZ;

    fn sine(hertz: f32) -> Vec<f32> {
        let step = std::f32::consts::TAU * hertz / 8000.0;
        (0_u16..16_000)
            .map(|n| (step * f32::from(n)).sin())
            .collect()
    }

    fn filtered(input: &[f32]) -> Vec<f32> {
        let mut output = vec![0.0; input.len()];
        biquad_df1_section(
            &HIGH_PASS_33HZ,
            input,
            &mut output,
            &mut Biquad2State::new(),
        );
        output
    }

    #[test]
    fn the_high_pass_removes_what_is_below_the_voice() {
        let loudness = |sound: &[f32]| sound.iter().skip(4000).map(|s| s * s).sum::<f32>().sqrt();
        for (hertz, expected) in [
            (5.0, 0.022),
            (20.0, 0.339),
            (33.3, 0.707),
            (100.0, 0.994),
            (1000.0, 1.0),
        ] {
            let sound = sine(hertz);
            let gain = loudness(&filtered(&sound)) / loudness(&sound);
            assert!((gain - expected).abs() < 0.003, "{hertz} Hz: {gain}");
        }
        let constant = filtered(&[1.0; 4000]);
        assert!(
            constant.iter().skip(2000).all(|s| s.abs() < 1e-3),
            "a constant disappears"
        );
    }

    #[test]
    fn the_next_call_goes_on_where_the_last_one_stopped() {
        let sound = sine(150.0);
        let whole = filtered(&sound);
        let mut state = Biquad2State::new();
        let mut parts = Vec::new();
        for frame in sound.chunks(160) {
            let mut output = [0.0; 160];
            biquad_df1_section(&HIGH_PASS_33HZ, frame, &mut output, &mut state);
            parts.extend(output);
        }
        assert_eq!(parts, whole, "frames of 160 samples or all at once");
    }

    #[test]
    fn the_shorter_slice_ends_it() {
        let mut state = Biquad2State::new();
        let mut output = [7.0; 4];
        biquad_df1_section(&HIGH_PASS_33HZ, &[0.25, 0.5], &mut output, &mut state);
        assert_eq!(output.map(|s| s < 7.0), [true, true, false, false]);
        assert_eq!([state.x2, state.x1], [0.25, 0.5], "the last two inputs");
    }
}
