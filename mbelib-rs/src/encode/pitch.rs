// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder/pitch_est.cc)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Finds the pitch of each frame, a port of `imbe_vocoder/pitch_est.cc` in
//! OP25.
//!
//! 1. [`compute_e_p`] gives every period from 21 to 122 samples, in steps of
//!    half a sample, an error. It is near 0 if the sound repeats after the
//!    period, and near 1 if not.
//! 2. The best period near that of the frame before is taken if the errors of
//!    the last three frames add up to at most 0.48 (`pitch_est.cc:200-226`).
//! 3. If not, [`PitchTracker::estimate`] takes the best of all periods, and
//!    [`PitchTracker::estimate_with_lookahead`] the one that fits best together
//!    with the two frames after it (`pitch_est.cc:229-270`). Only the second is
//!    in OP25.
//! 4. A sound that repeats after a period repeats after twice that period, too.
//!    So a half to a fifth of the period is tried as well
//!    (`pitch_est.cc:273-332`).
//!
//! The limits are those of OP25.

use super::stage::{PitchErrors, PitchHistory, PitchMetric, StageError, StageField};
use crate::encode::state::PITCH_EST_BUF_SIZE;
use crate::encode::window::WI;

/// `min_max_tbl[]` of OP25 (`pitch_est.cc:37`): for the period of a frame, the
/// periods that the next frame can have. The high byte of an entry is the first
/// index, the low byte the last.
#[rustfmt::skip]
const MIN_MAX_TBL: [u16; 203] = [
    0x0008, 0x0009, 0x000a, 0x000c, 0x000d, 0x000e, 0x000f, 0x0010, 0x0012, 0x0013,
    0x0014, 0x0115, 0x0216, 0x0218, 0x0319, 0x041a, 0x051b, 0x061c, 0x061e, 0x071f,
    0x0820, 0x0921, 0x0a22, 0x0a24, 0x0b25, 0x0c26, 0x0d27, 0x0e28, 0x0e2a, 0x0f2b,
    0x102c, 0x112d, 0x122e, 0x1230, 0x1331, 0x1432, 0x1533, 0x1634, 0x1636, 0x1737,
    0x1838, 0x1939, 0x1a3a, 0x1a3c, 0x1b3d, 0x1c3e, 0x1d3f, 0x1e40, 0x1e42, 0x1f43,
    0x2044, 0x2145, 0x2246, 0x2248, 0x2349, 0x244a, 0x254b, 0x264c, 0x264e, 0x274f,
    0x2850, 0x2951, 0x2a52, 0x2a54, 0x2b55, 0x2c56, 0x2d57, 0x2e58, 0x2e5a, 0x2f5b,
    0x305c, 0x315d, 0x325e, 0x3260, 0x3361, 0x3462, 0x3563, 0x3664, 0x3666, 0x3767,
    0x3868, 0x3969, 0x3a6a, 0x3a6c, 0x3b6d, 0x3c6e, 0x3d6f, 0x3e70, 0x3e72, 0x3f73,
    0x4074, 0x4175, 0x4276, 0x4278, 0x4379, 0x447a, 0x457b, 0x467c, 0x467e, 0x477f,
    0x4880, 0x4981, 0x4a82, 0x4a84, 0x4b85, 0x4c86, 0x4d87, 0x4e88, 0x4e8a, 0x4f8b,
    0x508c, 0x518d, 0x528e, 0x5290, 0x5391, 0x5492, 0x5593, 0x5694, 0x5696, 0x5797,
    0x5898, 0x5999, 0x5a9a, 0x5a9c, 0x5b9d, 0x5c9e, 0x5d9f, 0x5ea0, 0x5ea2, 0x5fa3,
    0x60a4, 0x61a5, 0x62a6, 0x62a8, 0x63a9, 0x64aa, 0x65ab, 0x66ac, 0x66ae, 0x67af,
    0x68b0, 0x69b1, 0x6ab2, 0x6ab4, 0x6bb5, 0x6cb6, 0x6db7, 0x6eb8, 0x6eba, 0x6fbb,
    0x70bc, 0x71bd, 0x72be, 0x72c0, 0x73c1, 0x74c2, 0x75c3, 0x76c4, 0x76c6, 0x77c7,
    0x78c8, 0x79c9, 0x7aca, 0x7aca, 0x7bca, 0x7cca, 0x7dca, 0x7eca, 0x7eca, 0x7fca,
    0x80ca, 0x81ca, 0x82ca, 0x82ca, 0x83ca, 0x84ca, 0x85ca, 0x86ca, 0x86ca, 0x87ca,
    0x88ca, 0x89ca, 0x8aca, 0x8aca, 0x8bca, 0x8cca, 0x8dca, 0x8eca, 0x8eca, 0x8fca,
    0x90ca, 0x91ca, 0x92ca, 0x92ca, 0x93ca, 0x94ca, 0x95ca, 0x96ca, 0x96ca, 0x97ca,
    0x98ca, 0x99ca, 0x9aca,
];

/// The most that the errors of three frames can add up to for a period near the
/// one before (`CNST_0_48_Q4_12` in OP25).
const CEB_THRESHOLD: f32 = 0.48;

/// Periods that are tried: 21 to 122 samples in steps of a half.
pub(crate) const PITCH_CANDIDATES: usize = 203;

/// Index of the period that stands in front of the first frame, 79 samples
/// (`prev_pitch = 158` in OP25, in half samples).
const PITCH_DEFAULT_IDX: usize = 116;

/// The period with this index, in samples.
#[inline]
#[expect(
    clippy::cast_precision_loss,
    reason = "an index below 203 is exact in f32"
)]
const fn idx_to_period(idx: usize) -> f32 {
    21.0 + (idx as f32) * 0.5
}

/// The index of the period that is nearest to this one.
#[inline]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the number is limited to 0 to 202 first"
)]
fn period_to_idx(period: f32) -> usize {
    let idx = ((period - 21.0) * 2.0).round();
    if idx < 0.0 {
        0
    } else if idx >= PITCH_CANDIDATES as f32 {
        PITCH_CANDIDATES - 1
    } else {
        idx as usize
    }
}

/// The pitch of one frame, found by a [`PitchTracker`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PitchEstimate {
    /// The period in samples at 8 kHz.
    pub(crate) period_samples: f32,
    /// 8000 / `period_samples`.
    pub(crate) f0_hz: f32,
    /// 1 less the error of the period. Below 0.05 the encoder sends the frame for
    /// silence.
    pub(crate) confidence: f32,
}

impl PitchEstimate {
    /// Makes a pitch from a period of at least two samples, for example one that
    /// another encoder found. A [`PitchTracker`] finds periods of 21 to 122.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Value`] for a period that is below two, infinite or
    /// not a number.
    pub fn new(period_samples: f32, confidence: PitchMetric) -> Result<Self, StageError> {
        if !period_samples.is_finite() || period_samples < 2.0 {
            return Err(StageError::Value {
                field: StageField::PitchPeriod,
                index: 0,
                value: period_samples,
            });
        }
        Ok(Self {
            period_samples,
            f0_hz: 8000.0 / period_samples,
            confidence: confidence.get(),
        })
    }
    /// The period in samples at 8 kHz.
    #[must_use]
    pub const fn period_samples(self) -> f32 {
        self.period_samples
    }
    /// The pitch in hertz.
    #[must_use]
    pub const fn f0_hz(self) -> f32 {
        self.f0_hz
    }
    /// How sure the pitch is, from 0 to 1: above about 0.5 for steady voiced
    /// speech, below 0.05 for noise or silence.
    #[must_use]
    pub const fn confidence(self) -> f32 {
        self.confidence
    }
}

/// Finds the pitch of each frame, with the two frames before in mind.
///
/// It needs the frames of one transmission in their order.
#[derive(Debug, Clone, Copy)]
#[expect(clippy::struct_field_names, reason = "the names of OP25")]
pub struct PitchTracker {
    /// Index of the period of the frame before.
    prev_pitch_idx: usize,
    /// Index of the period of the frame before that one.
    prev_prev_pitch_idx: usize,
    /// Error of the period of the frame before.
    prev_e_p: f32,
    /// Error of the period of the frame before that one.
    prev_prev_e_p: f32,
}

impl PitchTracker {
    /// Makes a tracker for a new transmission. It starts from a period of 79
    /// samples (101 Hz), as OP25 does.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            prev_pitch_idx: PITCH_DEFAULT_IDX,
            prev_prev_pitch_idx: PITCH_DEFAULT_IDX,
            prev_e_p: 0.0,
            prev_prev_e_p: 0.0,
        }
    }

    /// Finds the pitch of the newest frame without waiting for later ones.
    ///
    /// It takes the best period near that of the frame before if the errors of the
    /// last three frames add up to at most 0.48, and the best of all periods if
    /// not. Then it tries a half to a fifth of that period.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::ArithmeticRange`] if the samples are too large to
    /// compute with. The tracker then stays as it was.
    pub fn estimate(&mut self, history: PitchHistory<'_>) -> Result<PitchEstimate, StageError> {
        let errors = compute_e_p(history)?;
        Ok(self.estimate_scores(errors.scores()))
    }

    pub(crate) fn estimate_kernel(
        &mut self,
        pitch_est_buf: &[f32; PITCH_EST_BUF_SIZE],
    ) -> PitchEstimate {
        self.estimate_scores(&compute_e_p_kernel(pitch_est_buf))
    }

    fn estimate_scores(&mut self, e_p: &[f32; PITCH_CANDIDATES]) -> PitchEstimate {
        if e_p.iter().all(|&v| v >= 1.0 - f32::EPSILON) {
            // Silence: the period of the frame before, with no confidence at all.
            let period = idx_to_period(self.prev_pitch_idx);
            return PitchEstimate {
                period_samples: period,
                f0_hz: 8000.0 / period,
                confidence: 0.0,
            };
        }
        self.track_single_frame(e_p)
    }

    /// Chooses a period without later frames.
    fn track_single_frame(&mut self, e_p: &[f32; PITCH_CANDIDATES]) -> PitchEstimate {
        // The best period near that of the frame before (`pitch_est.cc:200-226`).
        let entry = MIN_MAX_TBL
            .get(self.prev_pitch_idx)
            .copied()
            .unwrap_or(0x0008);
        let min_idx = ((entry >> 8) & 0xFF) as usize;
        let max_idx = (entry & 0xFF) as usize;

        let mut pb = min_idx;
        let mut e_pb = e_p.get(min_idx).copied().unwrap_or(1.0);
        for idx in (min_idx + 1)..=max_idx.min(PITCH_CANDIDATES - 1) {
            let e_val = e_p.get(idx).copied().unwrap_or(1.0);
            if e_val < e_pb {
                e_pb = e_val;
                pb = idx;
            }
        }
        let ceb = e_pb + self.prev_e_p + self.prev_prev_e_p;

        let mut chosen_idx = if ceb <= CEB_THRESHOLD {
            pb
        } else {
            let mut best_idx = 0;
            let mut best_e = e_p.first().copied().unwrap_or(1.0);
            for (idx, &val) in e_p.iter().enumerate().skip(1) {
                if val < best_e {
                    best_e = val;
                    best_idx = idx;
                }
            }
            best_idx
        };

        // A half to a fifth of the period (`pitch_est.cc:273-332`).
        if chosen_idx >= 42 {
            let max_div = if chosen_idx < 84 {
                1
            } else if chosen_idx < 126 {
                2
            } else if chosen_idx < 168 {
                3
            } else {
                4
            };
            let cef_est = e_p.get(chosen_idx).copied().unwrap_or(1.0);
            for div in (1..=max_div).rev() {
                let base_period = idx_to_period(chosen_idx);
                let divisor = match div {
                    1 => 2.0_f32,
                    2 => 3.0,
                    3 => 4.0,
                    _ => 5.0,
                };
                let sub_period = base_period / divisor;
                if sub_period < 21.0 {
                    continue;
                }
                let sub_idx = period_to_idx(sub_period);
                let cef = e_p.get(sub_idx).copied().unwrap_or(1.0);

                let accept = cef <= 0.05
                    || (cef <= 0.4 && cef <= 3.5 * cef_est)
                    || (cef <= 0.85 && cef <= 1.7 * cef_est);
                if accept {
                    chosen_idx = sub_idx;
                    break;
                }
            }
        }

        let chosen_e = e_p.get(chosen_idx).copied().unwrap_or(1.0);

        self.prev_prev_pitch_idx = self.prev_pitch_idx;
        self.prev_prev_e_p = self.prev_e_p;
        self.prev_pitch_idx = chosen_idx;
        self.prev_e_p = chosen_e;

        let period = idx_to_period(chosen_idx);
        let confidence = (1.0 - chosen_e).clamp(0.0, 1.0);
        PitchEstimate {
            period_samples: period,
            f0_hz: 8000.0 / period,
            confidence,
        }
    }

    /// The indices of the last period and of the one before, then their errors.
    #[must_use]
    #[cfg(test)]
    pub(crate) const fn state(&self) -> (usize, usize, f32, f32) {
        (
            self.prev_pitch_idx,
            self.prev_prev_pitch_idx,
            self.prev_e_p,
            self.prev_prev_e_p,
        )
    }
}

impl Default for PitchTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PitchTracker {
    /// Finds the pitch of the frame `current` with the two frames after it in
    /// mind, which avoids taking twice or half the period.
    ///
    /// Compute the errors of each frame with [`compute_e_p`] when it comes; the
    /// result is then two frames, 40 ms, late.
    #[must_use]
    pub fn estimate_with_lookahead(
        &mut self,
        current: &PitchErrors,
        next: &PitchErrors,
        next_next: &PitchErrors,
    ) -> PitchEstimate {
        self.estimate_with_lookahead_kernel(current.scores(), next.scores(), next_next.scores())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one block in OP25, too, so that both can be read side by side"
    )]
    pub(crate) fn estimate_with_lookahead_kernel(
        &mut self,
        e_p_current: &[f32; PITCH_CANDIDATES],
        e_p_next: &[f32; PITCH_CANDIDATES],
        e_p_nextnext: &[f32; PITCH_CANDIDATES],
    ) -> PitchEstimate {
        // The best period near that of the frame before (`pitch_est.cc:200-226`).
        let entry = MIN_MAX_TBL
            .get(self.prev_pitch_idx)
            .copied()
            .unwrap_or(0x0008);
        let min_idx = ((entry >> 8) & 0xFF) as usize;
        let max_idx = (entry & 0xFF) as usize;
        let mut pb = min_idx;
        let mut e_pb = e_p_current.get(min_idx).copied().unwrap_or(1.0);
        for idx in (min_idx + 1)..=max_idx.min(PITCH_CANDIDATES - 1) {
            let e_val = e_p_current.get(idx).copied().unwrap_or(1.0);
            if e_val < e_pb {
                e_pb = e_val;
                pb = idx;
            }
        }
        let ceb = e_pb + self.prev_e_p + self.prev_prev_e_p;

        if ceb <= CEB_THRESHOLD {
            return self.commit_pitch(pb, e_pb);
        }

        // The best period together with the two frames after it
        // (`pitch_est.cc:229-270`). `e_p_nextnext_min` has, for each period of the next
        // frame, the least error of the frame after that.
        let mut e_p_nextnext_min = [1.0_f32; PITCH_CANDIDATES];
        for p1 in 0..PITCH_CANDIDATES {
            let entry = MIN_MAX_TBL.get(p1).copied().unwrap_or(0x0008);
            let min_p2 = ((entry >> 8) & 0xFF) as usize;
            let max_p2 = (entry & 0xFF) as usize;
            let mut best = e_p_nextnext.get(min_p2).copied().unwrap_or(1.0);
            for p2 in (min_p2 + 1)..=max_p2.min(PITCH_CANDIDATES - 1) {
                let v = e_p_nextnext.get(p2).copied().unwrap_or(1.0);
                if v < best {
                    best = v;
                }
            }
            if let Some(slot) = e_p_nextnext_min.get_mut(p1) {
                *slot = best;
            }
        }

        // For each period of this frame, the least sum of the errors of the next two.
        let mut e1p1_e2p2_est_save = [1.0_f32; PITCH_CANDIDATES];
        let mut p0_est = 0_usize;
        let mut cef_est = e_p_current[0] + e_p_next[0] + e_p_nextnext[0];
        for p0 in 0..PITCH_CANDIDATES {
            let entry = MIN_MAX_TBL.get(p0).copied().unwrap_or(0x0008);
            let min_p1 = ((entry >> 8) & 0xFF) as usize;
            let max_p1 = (entry & 0xFF) as usize;
            let mut e1p1_e2p2_est = e_p_next.get(p0).copied().unwrap_or(1.0)
                + e_p_nextnext_min.get(p0).copied().unwrap_or(1.0);
            for p1 in min_p1..=max_p1.min(PITCH_CANDIDATES - 1) {
                let cand = e_p_next.get(p1).copied().unwrap_or(1.0)
                    + e_p_nextnext_min.get(p1).copied().unwrap_or(1.0);
                if cand < e1p1_e2p2_est {
                    e1p1_e2p2_est = cand;
                }
            }
            if let Some(slot) = e1p1_e2p2_est_save.get_mut(p0) {
                *slot = e1p1_e2p2_est;
            }
            let cef = e_p_current.get(p0).copied().unwrap_or(1.0) + e1p1_e2p2_est;
            if cef < cef_est {
                cef_est = cef;
                p0_est = p0;
            }
        }

        // A half to a fifth of the period (`pitch_est.cc:273-332`), with the errors of
        // all three frames.
        let mut pf = p0_est;
        if pf >= 42 {
            let max_div = if pf < 84 {
                1
            } else if pf < 126 {
                2
            } else if pf < 168 {
                3
            } else {
                4
            };
            for div in (1..=max_div).rev() {
                let base_period = idx_to_period(pf);
                let divisor = match div {
                    1 => 2.0_f32,
                    2 => 3.0,
                    3 => 4.0,
                    _ => 5.0,
                };
                let sub_period = base_period / divisor;
                if sub_period < 21.0 {
                    continue;
                }
                let sub_idx = period_to_idx(sub_period);
                let cef_sub = e_p_current.get(sub_idx).copied().unwrap_or(1.0)
                    + e1p1_e2p2_est_save.get(sub_idx).copied().unwrap_or(1.0);
                let accept = cef_sub <= 0.05
                    || (cef_sub <= 0.4 && cef_sub <= 3.5 * cef_est)
                    || (cef_sub <= 0.85 && cef_sub <= 1.7 * cef_est);
                if accept {
                    pf = sub_idx;
                    break;
                }
            }
        }

        let cef_pf = e_p_current.get(pf).copied().unwrap_or(1.0)
            + e1p1_e2p2_est_save.get(pf).copied().unwrap_or(1.0);
        let (chosen, chosen_e) = if ceb <= cef_pf {
            (pb, e_pb)
        } else {
            (pf, e_p_current.get(pf).copied().unwrap_or(1.0))
        };
        self.commit_pitch(chosen, chosen_e)
    }

    /// Keeps the period for the next frames and returns it.
    fn commit_pitch(&mut self, chosen_idx: usize, chosen_e: f32) -> PitchEstimate {
        self.prev_prev_pitch_idx = self.prev_pitch_idx;
        self.prev_prev_e_p = self.prev_e_p;
        self.prev_pitch_idx = chosen_idx;
        self.prev_e_p = chosen_e;

        let period = idx_to_period(chosen_idx);
        let confidence = (1.0 - chosen_e).clamp(0.0, 1.0);
        PitchEstimate {
            period_samples: period,
            f0_hz: 8000.0 / period,
            confidence,
        }
    }
}

/// Computes how badly each pitch period explains the sound: the function `E(p)`
/// of IMBE. The input of [`PitchTracker::estimate_with_lookahead`].
///
/// # Errors
///
/// Returns [`StageError::ArithmeticRange`] if the samples are too large to
/// compute with.
pub fn compute_e_p(history: PitchHistory<'_>) -> Result<PitchErrors, StageError> {
    PitchErrors::new(compute_e_p_kernel(history.samples())).map_err(|_| {
        StageError::ArithmeticRange {
            field: StageField::PitchHistory,
        }
    })
}

#[expect(clippy::similar_names, reason = "the names of OP25")]
pub(crate) fn compute_e_p_kernel(
    pitch_est_buf: &[f32; PITCH_EST_BUF_SIZE],
) -> [f32; PITCH_CANDIDATES] {
    let mut windowed = [0.0_f32; PITCH_EST_BUF_SIZE];
    for (i, (&x, &w)) in pitch_est_buf.iter().zip(WI.iter()).enumerate() {
        if let Some(slot) = windowed.get_mut(i) {
            *slot = x * w;
        }
    }

    // The energy with the window applied once (`L_sum` in OP25).
    let l_sum: f32 = pitch_est_buf
        .iter()
        .zip(WI.iter())
        .map(|(&x, &w)| x * x * w)
        .sum();
    if l_sum < 1e-12 {
        // Silence: no period fits.
        return [1.0; PITCH_CANDIDATES];
    }

    // The energy with the window applied twice, scaled as by `L_shr(L_e0, 7)` in
    // OP25.
    let l_e0_raw: f32 = windowed.iter().map(|&x| x * x).sum();
    let l_e0 = l_e0_raw / 128.0;

    // How well the sound matches itself 21 to 150 samples later. The odd entries,
    // for half samples, are the mean of their neighbours.
    let mut corr = [0.0_f32; 259];
    for (i, shift) in (21..=150).enumerate() {
        let j = i * 2;
        if let Some(slot) = corr.get_mut(j) {
            let mut acc = 0.0_f32;
            for k in 0..(PITCH_EST_BUF_SIZE - shift) {
                let a = windowed.get(k).copied().unwrap_or(0.0);
                let b = windowed.get(k + shift).copied().unwrap_or(0.0);
                acc = a.mul_add(b, acc);
            }
            *slot = acc;
        }
    }
    for i in (1..258).step_by(2) {
        let prev = corr.get(i - 1).copied().unwrap_or(0.0);
        let next = corr.get(i + 1).copied().unwrap_or(0.0);
        if let Some(slot) = corr.get_mut(i) {
            let adjacent_correlation_sum = prev + next;
            *slot = 0.5 * adjacent_correlation_sum;
        }
    }

    let mut e_p = [0.0_f32; PITCH_CANDIDATES];
    for i in 0..PITCH_CANDIDATES {
        let index_step = 42 + i;
        let mut sum_corr = 0.0_f32;
        let mut j = i;
        while j <= 258 {
            sum_corr += corr.get(j).copied().unwrap_or(0.0);
            j += index_step;
        }
        let sum_corr_scaled = sum_corr / 64.0;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number up to 244 is exact in f32"
        )]
        let p = index_step as f32;
        let l_num = p.mul_add(-(l_e0 + sum_corr_scaled), l_sum);
        let ratio = (l_num / l_sum).clamp(0.0, 1.0);
        if let Some(slot) = e_p.get_mut(i) {
            *slot = ratio;
        }
    }
    e_p
}

#[cfg(test)]
mod tests {
    use super::{PITCH_CANDIDATES, PITCH_EST_BUF_SIZE, PitchTracker, idx_to_period, period_to_idx};

    #[test]
    fn idx_to_period_covers_op25_range() {
        assert!((idx_to_period(0) - 21.0).abs() < 1e-6);
        assert!((idx_to_period(1) - 21.5).abs() < 1e-6);
        assert!((idx_to_period(PITCH_CANDIDATES - 1) - 122.0).abs() < 1e-6);
    }

    #[test]
    fn period_to_idx_inverts_idx_to_period() {
        for idx in 0..PITCH_CANDIDATES {
            let p = idx_to_period(idx);
            assert_eq!(period_to_idx(p), idx);
        }
    }

    #[test]
    fn silent_input_gives_zero_confidence() {
        let buf = [0.0_f32; PITCH_EST_BUF_SIZE];
        let mut tracker = PitchTracker::new();
        let est = tracker.estimate_kernel(&buf);
        assert!(
            est.confidence.abs() < f32::EPSILON,
            "expected confidence 0 on silent input, got {}",
            est.confidence
        );
    }

    /// A pure tone also repeats after twice its period, so both are right.
    #[test]
    fn sine_at_150hz_lands_on_valid_octave() {
        let mut buf = [0.0_f32; PITCH_EST_BUF_SIZE];
        let f0_hz = 150.0_f32;
        let sr = 8000.0_f32;
        for (i, slot) in buf.iter_mut().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "an index below 301 is exact in f32"
            )]
            let t = i as f32;
            *slot = (t * 2.0 * std::f32::consts::PI * f0_hz / sr).sin();
        }
        let mut tracker = PitchTracker::new();
        for _ in 0..20 {
            let _ = tracker.estimate_kernel(&buf);
        }
        let est = tracker.estimate_kernel(&buf);
        let acceptable_periods = [53.3_f32, 106.6];
        let matched = acceptable_periods
            .iter()
            .any(|&target| (est.period_samples - target).abs() < 3.0);
        assert!(
            matched,
            "period {:.2} not within 3 of 53.3 or 106.6 (f0={:.1}, conf={:.3})",
            est.period_samples, est.f0_hz, est.confidence
        );
    }

    /// The same frame three times. A tone with a period of 40 samples also repeats
    /// after 80 and 120.
    #[test]
    fn sine_at_200hz_gives_a_valid_period_with_lookahead() {
        use super::compute_e_p_kernel as compute_e_p;
        let mut buf = [0.0_f32; PITCH_EST_BUF_SIZE];
        let f0_hz = 200.0_f32;
        let sr = 8000.0_f32;
        for (i, slot) in buf.iter_mut().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "an index below 301 is exact in f32"
            )]
            let t = i as f32;
            *slot = (t * 2.0 * std::f32::consts::PI * f0_hz / sr).sin();
        }
        let e_p = compute_e_p(&buf);
        let mut tracker = PitchTracker::new();
        for _ in 0..5 {
            let _ = tracker.estimate_with_lookahead_kernel(&e_p, &e_p, &e_p);
        }
        let est = tracker.estimate_with_lookahead_kernel(&e_p, &e_p, &e_p);
        let valid = [40.0_f32, 80.0, 120.0];
        let matched = valid.iter().any(|&m| (est.period_samples - m).abs() < 3.0);
        assert!(
            matched,
            "period {:.2} not within 3 of any multiple of 40 ({valid:?}); \
             conf={:.3}",
            est.period_samples, est.confidence
        );
        assert!(est.confidence > 0.9, "confidence {:.3}", est.confidence);
    }

    #[test]
    fn later_frames_decide_between_two_periods() {
        let errors = |fitting: &[usize]| {
            std::array::from_fn(|index| if fitting.contains(&index) { 0.5 } else { 0.9 })
        };
        let [short, long] = [40.0, 80.0].map(period_to_idx);
        for later in [short, long] {
            let mut tracker = PitchTracker::new();
            // The errors of these two frames keep the tracker from staying near the
            // period before.
            let noise = errors(&[]);
            for _ in 0..2 {
                let _ = tracker.estimate_with_lookahead_kernel(&noise, &noise, &noise);
            }
            let both = errors(&[short, long]);
            let estimate = tracker.estimate_with_lookahead_kernel(&both, &both, &errors(&[later]));
            assert_eq!(
                period_to_idx(estimate.period_samples),
                later,
                "the period that fits the last frame as well"
            );
        }
    }

    /// Three harmonics, as in a voice. The period is found, not twice the period.
    #[test]
    fn voice_like_signal_locks_to_true_period() {
        let mut buf = [0.0_f32; PITCH_EST_BUF_SIZE];
        let f0_hz = 150.0_f32;
        let sr = 8000.0_f32;
        let harmonics = [1.0_f32, 0.6, 0.35, 0.2];
        for (i, slot) in buf.iter_mut().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "an index below 301 is exact in f32"
            )]
            let t = i as f32;
            let mut sum = 0.0_f32;
            for (k, &amp) in harmonics.iter().enumerate() {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a number up to 4 is exact in f32"
                )]
                let harm = (k + 1) as f32;
                let harmonic_sample =
                    amp * (t * 2.0 * std::f32::consts::PI * f0_hz * harm / sr).sin();
                sum += harmonic_sample;
            }
            *slot = sum * 0.4;
        }
        let mut tracker = PitchTracker::new();
        for _ in 0..20 {
            let _ = tracker.estimate_kernel(&buf);
        }
        let est = tracker.estimate_kernel(&buf);
        let expected = 53.3_f32;
        assert!(
            (est.period_samples - expected).abs() < 3.0,
            "period {:.2} off from 53.3 (err {:.2}); harmonic signal \
             should break the octave tie; f0={:.1}, conf={:.3}",
            est.period_samples,
            (est.period_samples - expected).abs(),
            est.f0_hz,
            est.confidence,
        );
    }

    #[test]
    fn state_rolls_forward_each_frame() {
        let mut buf = [0.0_f32; PITCH_EST_BUF_SIZE];
        let f0_hz = 150.0_f32;
        let sr = 8000.0_f32;
        for (i, slot) in buf.iter_mut().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "an index below 301 is exact in f32"
            )]
            let t = i as f32;
            *slot = (t * 2.0 * std::f32::consts::PI * f0_hz / sr).sin();
        }
        let mut tracker = PitchTracker::new();
        let (init_idx, _, _, _) = tracker.state();
        let _ = tracker.estimate_kernel(&buf);
        let (p1, pp1, _, _) = tracker.state();
        let _ = tracker.estimate_kernel(&buf);
        let (p2, pp2, _, _) = tracker.state();
        assert_eq!(
            pp1, init_idx,
            "first frame: prev_prev should be initial default"
        );
        assert_eq!(
            pp2, p1,
            "second frame: prev_prev should be first frame's chosen idx"
        );
        let _ = p2;
    }
}
