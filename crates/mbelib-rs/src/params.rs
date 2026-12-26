// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The parameters of a frame. A voice is a sum of harmonics of one pitch, each
//! with an amplitude and either voiced or noise.
//!
//! The names are those of `mbe_parms` in mbelib (`mbelib.h`,
//! <https://github.com/szechyjs/mbelib>, ISC license). The arrays count the
//! harmonics from 1, as the AMBE specification does. Entry 0 is not used.

/// Length of the arrays: 56 harmonics, the most that a frame can have, and
/// entry 0.
pub(crate) const MAX_BANDS: usize = 57;

/// The parameters of one frame, and what the next frame needs from it.
///
/// The gain and the amplitudes of a frame are sent as the difference to the
/// frame before, and the sound of two frames overlaps.
#[derive(Debug, Clone)]
pub(crate) struct MbeParams {
    /// The pitch in radians per sample. A low voice has a low number and many
    /// harmonics.
    pub(crate) w0: f32,

    /// The number of harmonics: 9 to 56, or 0 in front of the first frame.
    pub(crate) l: usize,

    /// Whether each harmonic is voiced, a wave, or unvoiced, noise.
    pub(crate) vl: [bool; MAX_BANDS],

    /// The amplitude of each harmonic.
    pub(crate) ml: [f32; MAX_BANDS],

    /// The binary logarithm of each amplitude, as the frame gives it.
    pub(crate) log2_ml: [f32; MAX_BANDS],

    /// The phase of each harmonic at the end of the frame, in radians: `psi_l`,
    /// moved at random for the harmonics above the first quarter if some are noise.
    pub(crate) phi_l: [f32; MAX_BANDS],

    /// The phase of each harmonic at the end of the frame if the pitch goes evenly
    /// from that of the frame before to this one, in radians.
    pub(crate) psi_l: [f32; MAX_BANDS],

    /// The gain, a binary logarithm. Half of the gain of the frame before is in it.
    pub(crate) gamma: f32,

    // What [`crate::adaptive`] keeps.
    /// How loud the last frames were, as a sum of squares.
    pub(crate) local_energy: f32,

    /// The most that the amplitudes of the frame can add up to.
    pub(crate) amplitude_threshold: i32,

    /// Corrected bits as a share of the 72 bits of the frame.
    pub(crate) error_rate: f32,

    /// Corrected bits in the two protected codewords.
    pub(crate) error_count_total: i32,

    /// How many frames in a row have repeated the last good one, because they were
    /// damaged or did not arrive. From the third on, noise is played.
    pub(crate) repeat_count: i32,

    // What [`crate::unvoiced_fft`] keeps.
    /// The noise of this frame, which still sounds in the next one.
    pub(crate) previous_uw: [f32; 256],

    /// The state of the noise generator, or -1 before the first frame.
    pub(crate) noise_seed: f32,

    /// The last 96 values of the generator. The next frame starts with them.
    pub(crate) noise_overlap: [f32; 96],
}

impl MbeParams {
    /// Silence, the frame before the first one.
    pub(crate) const fn new() -> Self {
        Self {
            w0: 0.0,
            l: 0,
            vl: [false; MAX_BANDS],
            ml: [0.0; MAX_BANDS],
            log2_ml: [0.0; MAX_BANDS],
            phi_l: [0.0; MAX_BANDS],
            psi_l: [0.0; MAX_BANDS],
            gamma: 0.0,
            local_energy: 75000.0,
            amplitude_threshold: 20480,
            error_rate: 0.0,
            error_count_total: 0,
            repeat_count: 0,
            previous_uw: [0.0; 256],
            noise_seed: -1.0,
            noise_overlap: [0.0; 96],
        }
    }

    /// Takes over the parameters of the previous frame, which counts as one
    /// more repeated frame.
    ///
    /// `previous` holds the parameters before the spectral enhancement, as in
    /// `mbe_useLastMbeParms` of mbelib: a repeated frame is enhanced once.
    pub(crate) fn repeat(&mut self, previous: &Self) {
        self.clone_from(previous);
        self.repeat_count += 1;
    }
}
