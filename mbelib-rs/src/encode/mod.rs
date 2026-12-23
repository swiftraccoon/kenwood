// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! AMBE 3600×2400 encoder.
//!
//! A port of `ambe_encoder.cc` by Max H. Parke (KA1RBI) and of the IMBE
//! analyzer `imbe_vocoder` by Pavel Yazev, both from OP25. It uses the
//! codebooks of the decoder, [`crate::tables`].

pub use encoder::{AmbeEncoder, EncoderOptions, PitchTracking};
pub use state::InputFilter;

mod analyze;
mod dc_rmv;
mod encoder;
mod interleave;
mod pack;
mod pe_lpf;
mod pitch;
mod pitch_quant;
mod quantize;
mod spectral;
mod stage;
mod state;
mod vuv;
mod window;
mod wr_sp;

#[cfg(feature = "kenwood-tables")]
pub mod kenwood;

pub mod stages {
    //! The steps of the encoder one by one, to compare them with another encoder.
    //!
    //! To encode, use [`AmbeEncoder`](crate::AmbeEncoder); it does all of them.
    //!
    //! | Step | Function | Result |
    //! |---|---|---|
    //! | filter a frame and transform it | [`analyze_frame`] | [`Spectrum`], and the [`PitchHistory`] in [`EncoderBuffers`] |
    //! | find the pitch | [`PitchTracker::estimate`], or [`compute_e_p`] for three frames and [`PitchTracker::estimate_with_lookahead`] | [`PitchEstimate`] |
    //! | measure each harmonic and tell voice from noise | [`detect_vuv_and_sa`] | [`VuvDecisions`], [`SpectralAmplitudes`] |
    //! | choose the codebook entries | [`quantize()`] | the 49 data bits in [`QuantizeOutcome`] |
    //! | order the 72 bits of a frame with its error correction | [`pack_frame`] | the nine bytes |
    //!
    //! Every input type checks its values. A function returns a [`StageError`] if
    //! valid inputs lead to a number that is too large for an `f32`, and leaves the
    //! state that it was given as it was.
    //!
    //! ```
    //! use mbelib_rs::PcmFrame;
    //! use mbelib_rs::stages::{
    //!     EncoderBuffers, FftPlan, FundamentalBin, PitchMetric, PitchTracker, PrevFrameState,
    //!     VuvState, analyze_frame, detect_vuv_and_sa, quantize,
    //! };
    //!
    //! let sound = PcmFrame::from([0; 160]);
    //! let mut buffers = EncoderBuffers::new();
    //! let spectrum = analyze_frame(&sound, &mut buffers, &mut FftPlan::new());
    //! let pitch = PitchTracker::new().estimate(buffers.pitch_est_buf())?;
    //! let (voicing, amplitudes) = detect_vuv_and_sa(
    //!     &spectrum,
    //!     FundamentalBin::new(256.0 / pitch.period_samples())?,
    //!     &mut VuvState::new(),
    //!     PitchMetric::new(1.0 - pitch.confidence())?,
    //! )?;
    //! let outcome = quantize(pitch, voicing, &amplitudes, &PrevFrameState::ZERO)?;
    //! assert!(outcome.data_bits().iter().all(|&bit| bit <= 1));
    //! # Ok::<(), Box<dyn std::error::Error>>(())
    //! ```
    //!
    //! The examples `validate_analysis_vs_op25`, `validate_dp_vs_op25`,
    //! `validate_quantize_vs_op25` and `validate_bvec_vs_op25` compare these steps
    //! with a trace that OP25 wrote for the same sound.

    pub use super::analyze::{FftPlan, analyze_frame};
    pub use super::pack::pack_frame;
    pub use super::pitch::{PitchEstimate, PitchTracker, compute_e_p};
    pub use super::quantize::{PrevFrameState, QuantizeOutcome, quantize};
    pub use super::spectral::{MAX_HARMONICS, SpectralAmplitudes};
    pub use super::stage::{
        CodewordBits, FundamentalBin, PITCH_ERROR_CANDIDATES, PITCH_HISTORY_SAMPLES, PitchErrors,
        PitchHistory, PitchMetric, SPECTRUM_BINS, Spectrum, StageError, StageField,
    };
    pub use super::state::EncoderBuffers;
    pub use super::vuv::{MAX_BANDS, VuvDecisions, VuvState, detect_vuv_and_sa};
}
