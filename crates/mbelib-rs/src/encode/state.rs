// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder)
// SPDX-FileCopyrightText: 2016 Max H. Parke KA1RBI (OP25 ambe_encoder)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! What the encoder keeps of the sound: the last 301 samples and the state of
//! its filters.
//!
//! The sizes are those of `imbe_vocoder` in OP25.

use super::stage::PitchHistory;

/// The filter that takes the lowest frequencies out of the sound before the
/// encoder analyzes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputFilter {
    /// The first-order filter of OP25, which weakens 13 Hz by 3 dB.
    #[default]
    Reference,
    /// The second-order filter of the TH-D75, which weakens 33 Hz by 3 dB.
    #[cfg(feature = "kenwood-tables")]
    Kenwood,
}

/// Samples of a frame, 20 ms at 8 kHz.
pub(crate) const FRAME: usize = 160;

/// Samples in which the encoder looks for the pitch: the newest frame and the
/// 141 samples before it. The longest period, 122 samples, fits in twice.
pub(crate) const PITCH_EST_BUF_SIZE: usize = 301;

/// Coefficients of the filter in [`crate::encode::pe_lpf`].
pub(crate) const PE_LPF_ORD: usize = 21;

/// Samples of the transform in [`crate::encode::analyze`].
pub(crate) const FFT_LENGTH: usize = 256;

/// Entries of [`crate::encode::window::WR_HALF`], which are half of the window
/// and its middle.
pub(crate) const WR_HALF_LEN: usize = 111;

/// The last 301 samples of a transmission and the state of the filters, for
/// [`analyze_frame`](crate::stages::analyze_frame).
#[derive(Debug)]
pub struct EncoderBuffers {
    /// The samples behind both filters, for the pitch.
    pub(crate) pitch_est_buf: [f32; PITCH_EST_BUF_SIZE],
    /// The samples behind the first filter, for the spectrum.
    pub(crate) pitch_ref_buf: [f32; PITCH_EST_BUF_SIZE],
    /// The last inputs of the low-pass filter.
    pub(crate) pe_lpf_mem: [f32; PE_LPF_ORD],
    /// State of [`InputFilter::Reference`].
    pub(crate) dc_rmv_mem: f32,
    /// State of [`InputFilter::Kenwood`].
    #[cfg(feature = "kenwood-tables")]
    pub(crate) kenwood_hpf_mem: crate::encode::kenwood::filter::Biquad2State,
    pub(crate) input_filter: InputFilter,
}

impl EncoderBuffers {
    /// The state at the start of a transmission, with [`InputFilter::Reference`].
    #[must_use]
    pub const fn new() -> Self {
        Self::with_input_filter(InputFilter::Reference)
    }

    /// The state at the start of a transmission, with the filter `input_filter`.
    #[must_use]
    pub const fn with_input_filter(input_filter: InputFilter) -> Self {
        Self {
            pitch_est_buf: [0.0; PITCH_EST_BUF_SIZE],
            pitch_ref_buf: [0.0; PITCH_EST_BUF_SIZE],
            pe_lpf_mem: [0.0; PE_LPF_ORD],
            dc_rmv_mem: 0.0,
            #[cfg(feature = "kenwood-tables")]
            kenwood_hpf_mem: crate::encode::kenwood::filter::Biquad2State::new(),
            input_filter,
        }
    }

    /// Moves both histories on by one frame, to make room for a new one at the end.
    pub(crate) fn shift_pitch_history(&mut self) {
        self.pitch_est_buf.copy_within(FRAME..PITCH_EST_BUF_SIZE, 0);
        self.pitch_ref_buf.copy_within(FRAME..PITCH_EST_BUF_SIZE, 0);
    }

    /// The filtered sound for [`crate::stages::PitchTracker::estimate`] and
    /// [`crate::stages::compute_e_p`].
    #[must_use]
    pub const fn pitch_est_buf(&self) -> PitchHistory<'_> {
        PitchHistory(&self.pitch_est_buf)
    }

    /// The filter that was chosen.
    #[must_use]
    pub const fn input_filter(&self) -> InputFilter {
        self.input_filter
    }
}

impl Default for EncoderBuffers {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{EncoderBuffers, FRAME, PE_LPF_ORD, PITCH_EST_BUF_SIZE};

    /// Compares the bits, since Clippy refuses `==` for floating-point numbers.
    fn is_zero(x: f32) -> bool {
        x.to_bits() == 0 || x.to_bits() == (1u32 << 31)
    }

    #[test]
    fn fresh_buffers_are_zero() {
        let b = EncoderBuffers::new();
        assert!(b.pitch_est_buf.iter().all(|&x| is_zero(x)));
        assert!(b.pitch_ref_buf.iter().all(|&x| is_zero(x)));
        assert!(b.pe_lpf_mem.iter().all(|&x| is_zero(x)));
        assert!(is_zero(b.dc_rmv_mem));
    }

    #[test]
    fn shift_moves_content_by_frame() {
        let mut b = EncoderBuffers::new();
        // Every sample is its own index.
        #[expect(
            clippy::cast_precision_loss,
            reason = "an index below 301 is exact in f32"
        )]
        for (i, (est, refb)) in b
            .pitch_est_buf
            .iter_mut()
            .zip(b.pitch_ref_buf.iter_mut())
            .enumerate()
        {
            *est = i as f32;
            *refb = i as f32;
        }
        b.shift_pitch_history();
        for (i, &got) in b
            .pitch_est_buf
            .iter()
            .enumerate()
            .take(PITCH_EST_BUF_SIZE - FRAME)
        {
            #[expect(
                clippy::cast_precision_loss,
                reason = "an index below 301 is exact in f32"
            )]
            let expected = (i + FRAME) as f32;
            assert!(
                (got - expected).abs() < f32::EPSILON,
                "pitch_est_buf[{i}] = {got}, expected {expected}",
            );
        }
    }

    #[test]
    fn the_sizes_are_those_of_op25() {
        // `imbe.h` in OP25 sets them.
        assert_eq!(FRAME, 160);
        assert_eq!(PITCH_EST_BUF_SIZE, 301);
        assert_eq!(PE_LPF_ORD, 21);
    }
}
