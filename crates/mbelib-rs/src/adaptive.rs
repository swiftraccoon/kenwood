// SPDX-FileCopyrightText: 2025 arancormonk (mbelib-neo)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Keeps damaged frames from being too loud (algorithms 111 to 116 of JMBE),
//! and makes the quiet noise for lost ones.
//!
//! A frame with corrected bits can have wrong parameters, which sound like a
//! crack. Two limits soften it:
//!
//! 1. A harmonic that is much louder than the frames before is played as a
//!    voice, not as noise (112, 113). This limit is only for frames with
//!    corrected bits.
//! 2. The amplitudes of a frame add up to at most 20,480, or else all are
//!    scaled down (114 to 116). For a damaged frame the limit is that of the
//!    frame before plus 6000, less 300 for each corrected bit. A D-STAR frame
//!    has at most six of them, so there the limit never falls.
//!
//! A port of `mbe_adaptive.c` in arancormonk/mbelib-neo (GPL-2.0-or-later).

use crate::history::MAX_FRAME_REPEATS;
use crate::params::MbeParams;

/// Loudness in front of the first frame.
const DEFAULT_LOCAL_ENERGY: f32 = 75_000.0;
/// The least loudness that is remembered.
const MIN_LOCAL_ENERGY: f32 = 10_000.0;
/// Share of the loudness so far in the new one.
const ENERGY_SMOOTH_ALPHA: f32 = 0.95;
/// Share of this frame in the new loudness.
const ENERGY_SMOOTH_BETA: f32 = 0.05;
/// The most that the amplitudes of a good frame can add up to.
const DEFAULT_AMPLITUDE_THRESHOLD: i32 = 20_480;
/// Above this share of corrected bits [`ADAPTIVE_ALT`] sets the limit. With the
/// 72 bits of D-STAR a single one is above it.
const ERROR_THRESHOLD_ENTRY: f32 = 0.0125;
/// Up to this share, and with at most four corrected bits, no harmonic is made
/// a voice.
const ERROR_THRESHOLD_LOW: f32 = 0.005;
/// Factor of the limit for few corrected bits.
const ADAPTIVE_GAIN: f32 = 45.255;
/// How fast that limit falls with the share of corrected bits.
const ADAPTIVE_EXPONENT: f32 = 277.26;
/// Factor of the limit for many corrected bits.
const ADAPTIVE_ALT: f32 = 1.414;
/// What each corrected bit takes away again.
const AMPLITUDE_PENALTY_PER_ERROR: i32 = 300;
/// What a damaged frame adds to the limit of the frame before.
const AMPLITUDE_BASE: i32 = 6_000;
/// Above this share of corrected bits noise is played. D-STAR does not get
/// there: a frame has at most six corrected bits of 72, 8.3 %.
const MUTING_THRESHOLD_AMBE: f32 = 0.096;

/// Whether to play noise instead of this frame.
pub(crate) fn requires_muting(params: &MbeParams) -> bool {
    params.error_rate > MUTING_THRESHOLD_AMBE || params.repeat_count >= MAX_FRAME_REPEATS
}

/// Applies the limits to the amplitudes and the voicing of a frame.
///
/// `pre_enhance_rm0` is the sum of the squares of the amplitudes before the
/// spectrum was sharpened. Without it the present amplitudes count.
pub(crate) fn apply_adaptive_smoothing(
    cur: &mut MbeParams,
    prev: &MbeParams,
    pre_enhance_rm0: Option<f32>,
) {
    let big_l = cur.l;
    let error_rate = cur.error_rate;
    let error_total = cur.error_count_total;

    // 111.
    let rm0 = pre_enhance_rm0.unwrap_or_else(|| {
        let mut sum = 0.0_f32;
        for l in 1..=big_l {
            let ml = cur.ml.get(l).copied().unwrap_or(0.0);
            sum = ml.mul_add(ml, sum);
        }
        sum
    });

    let prev_energy = if prev.local_energy < MIN_LOCAL_ENERGY {
        DEFAULT_LOCAL_ENERGY
    } else {
        prev.local_energy
    };

    cur.local_energy = ENERGY_SMOOTH_ALPHA
        .mul_add(prev_energy, ENERGY_SMOOTH_BETA * rm0)
        .max(MIN_LOCAL_ENERGY);

    // 112.
    let vm = if error_rate <= ERROR_THRESHOLD_LOW && error_total <= 4 {
        f32::MAX
    } else {
        // The loudness to the power of 3/8.
        let x8 = cur.local_energy.sqrt().sqrt().sqrt();
        let energy = x8 * x8 * x8;
        if error_rate <= ERROR_THRESHOLD_ENTRY {
            (ADAPTIVE_GAIN * energy) / (ADAPTIVE_EXPONENT * error_rate).exp()
        } else {
            ADAPTIVE_ALT * energy
        }
    };

    // 113.
    for l in 1..=big_l {
        let ml = cur.ml.get(l).copied().unwrap_or(0.0);
        if ml > vm
            && let Some(slot) = cur.vl.get_mut(l)
        {
            *slot = true;
        }
    }

    // 114.
    let mut am = 0.0_f32;
    for l in 1..=big_l {
        am += cur.ml.get(l).copied().unwrap_or(0.0);
    }

    // 115.
    let prev_threshold = if prev.amplitude_threshold <= 0 {
        DEFAULT_AMPLITUDE_THRESHOLD
    } else {
        prev.amplitude_threshold
    };
    let tm = if error_rate <= ERROR_THRESHOLD_LOW && error_total <= 6 {
        DEFAULT_AMPLITUDE_THRESHOLD
    } else {
        AMPLITUDE_BASE - (AMPLITUDE_PENALTY_PER_ERROR * error_total) + prev_threshold
    };
    cur.amplitude_threshold = tm;

    // 116.
    #[expect(
        clippy::cast_precision_loss,
        reason = "exact for 2700 damaged frames in a row, and close enough after that"
    )]
    let tm_f = tm as f32;
    if am > tm_f && am > 0.0 {
        let scale = tm_f / am;
        for l in 1..=big_l {
            if let Some(slot) = cur.ml.get_mut(l) {
                *slot *= scale;
            }
        }
    }
}

/// Makes the noise for a frame that is not played: white, with 0.3 % of the
/// full scale, as in JMBE.
pub(crate) fn synthesize_comfort_noise(output: &mut [f32; 160], rng_state: &mut u64) {
    // The samples are multiplied by 7 later.
    const GAIN: f32 = (0.003 * 32_767.0) / 7.0;

    for sample in output {
        let bits = java_random_next_bits(rng_state, 24);
        #[expect(clippy::cast_precision_loss, reason = "24 bits are exact in f32")]
        let u = ((bits as f32) / 16_777_216.0_f32).mul_add(2.0, -1.0);
        *sample = u * GAIN;
    }
}

/// The generator of `java.util.Random`, which JMBE uses. Returns its top `bits`
/// bits.
const fn java_random_next_bits(state: &mut u64, bits: u32) -> u32 {
    const MULT: u64 = 0x5_DEEC_E66D;
    const ADD: u64 = 0xB;
    const MASK: u64 = (1 << 48) - 1;
    *state = (state.wrapping_mul(MULT).wrapping_add(ADD)) & MASK;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "at most 24 of the 48 bits are left"
    )]
    {
        (*state >> (48 - bits)) as u32
    }
}

/// The state after `new Random(0x12345678)`, as in JMBE.
pub(crate) const COMFORT_NOISE_INIT_SEED: u64 = 0x1234_5678 ^ 0x5_DEEC_E66D;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_smoothing_at_zero_error() {
        let mut cur = MbeParams::new();
        let prev = MbeParams::new();
        cur.l = 12;
        cur.error_rate = 0.0;
        cur.error_count_total = 0;
        let l = cur.l;
        for slot in cur.ml.iter_mut().skip(1).take(l) {
            *slot = 0.5;
        }
        let original = cur.ml;

        apply_adaptive_smoothing(&mut cur, &prev, Some(3.0));

        for (l, (got, expected)) in cur
            .ml
            .iter()
            .zip(original.iter())
            .enumerate()
            .take(cur.l + 1)
            .skip(1)
        {
            assert!(
                (got - expected).abs() < 1e-6,
                "band {l}: changed from {expected} to {got}"
            );
        }
    }

    #[test]
    fn high_error_engages_smoothing() {
        let mut cur = MbeParams::new();
        let prev = MbeParams::new();
        cur.l = 20;
        cur.error_rate = 0.05;
        cur.error_count_total = 10;
        let l = cur.l;
        for slot in cur.ml.iter_mut().skip(1).take(l) {
            *slot = 1000.0;
        }

        apply_adaptive_smoothing(&mut cur, &prev, Some(20_000_000.0));

        assert!(cur.local_energy >= MIN_LOCAL_ENERGY);
        assert!(cur.amplitude_threshold != DEFAULT_AMPLITUDE_THRESHOLD);
    }

    #[test]
    fn the_noise_is_quiet_and_always_the_same() {
        let mut state1 = COMFORT_NOISE_INIT_SEED;
        let mut state2 = COMFORT_NOISE_INIT_SEED;
        let mut buf1 = [0.0_f32; 160];
        let mut buf2 = [0.0_f32; 160];
        synthesize_comfort_noise(&mut buf1, &mut state1);
        synthesize_comfort_noise(&mut buf2, &mut state2);

        for (i, (&a, &b)) in buf1.iter().zip(buf2.iter()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "sample {i}: {a} vs {b}");
        }

        let max_abs = buf1.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        assert!(max_abs < 20.0, "max abs {max_abs} too large");
        assert!(max_abs > 0.0, "should not be silent");
    }

    #[test]
    fn muting_threshold() {
        let mut params = MbeParams::new();
        params.error_rate = 0.05;
        assert!(!requires_muting(&params));
        params.error_rate = 0.10;
        assert!(requires_muting(&params));
    }

    #[test]
    fn repeat_count_muting() {
        let mut params = MbeParams::new();
        params.repeat_count = MAX_FRAME_REPEATS - 1;
        assert!(!requires_muting(&params));
        params.repeat_count = MAX_FRAME_REPEATS;
        assert!(requires_muting(&params));
    }
}
