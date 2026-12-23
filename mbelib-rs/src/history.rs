// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! From a corrected frame to the parameters that it is played with: what
//! becomes of damaged, lost and special frames.
//!
//! The rules are those of `mbe_processAmbe2400Dataf`
//! (`mbelib/ambe3600x2400.c:655-713`).

use crate::decode::{self, FrameStatus};
use crate::frame::CorrectedFrame;
use crate::params::MbeParams;
use crate::unpack::AMBE_FRAME_BITS;

/// A voice frame with more corrected bits than this is not used, because at
/// such a rate the Golay code often corrects to the wrong codeword.
const MAX_CORRECTED_BITS: u32 = 3;

/// How many frames in a row can repeat the last good one.
pub(crate) const MAX_FRAME_REPEATS: i32 = 3;

/// What a frame turned out to be.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Outcome {
    /// Speech, with its parameters in [`History::current`].
    Speech {
        /// They are those of the frame before.
        repeated: bool,
    },
    /// The fourth damaged or missing frame in a row.
    Lost,
    /// A frame that its sender marks as lost.
    Erasure,
    /// A tone.
    Tone {
        /// As in [`FrameStatus::Tone`].
        index: u8,
        /// As in [`FrameStatus::Tone`].
        volume: u8,
    },
}

/// The parameters of the newest frame of a transmission and of the one before.
///
/// Start a new history after any other [`Outcome`] than speech.
#[derive(Debug, Clone)]
pub(crate) struct History {
    /// The parameters to play. They may be changed; the next frame is read with an
    /// unchanged copy.
    pub(crate) current: MbeParams,
    previous: MbeParams,
}

impl History {
    pub(crate) const fn new() -> Self {
        Self {
            current: MbeParams::new(),
            previous: MbeParams::new(),
        }
    }

    /// Reads the next frame.
    pub(crate) fn read(&mut self, frame: &CorrectedFrame) -> Outcome {
        match decode::decode_params(&frame.data, &mut self.current, &self.previous) {
            FrameStatus::Voice if frame.total_errors > MAX_CORRECTED_BITS => {
                self.repeat(frame.total_errors)
            }
            FrameStatus::Voice => {
                self.current.repeat_count = 0;
                self.keep(frame.total_errors);
                Outcome::Speech { repeated: false }
            }
            FrameStatus::Erasure => Outcome::Erasure,
            FrameStatus::Tone { index, volume } => Outcome::Tone { index, volume },
        }
    }

    /// Repeats the frame before in place of a damaged one with `errors` corrected
    /// bits, or of one that did not arrive.
    pub(crate) fn repeat(&mut self, errors: u32) -> Outcome {
        if self.previous.repeat_count >= MAX_FRAME_REPEATS {
            return Outcome::Lost;
        }
        self.current.repeat(&self.previous);
        self.keep(errors);
        Outcome::Speech { repeated: true }
    }

    fn keep(&mut self, errors: u32) {
        #[expect(
            clippy::cast_possible_wrap,
            clippy::cast_precision_loss,
            reason = "a frame has 72 bits"
        )]
        {
            self.current.error_count_total = errors as i32;
            self.current.error_rate = errors as f32 / AMBE_FRAME_BITS as f32;
        }
        self.previous.clone_from(&self.current);
    }
}
