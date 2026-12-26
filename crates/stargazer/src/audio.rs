// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Decodes the speech of a recording.

use mbelib_rs::AmbeDecoder;

use crate::capture::{FrameRecord, GapInference};

/// The speech of a transmission.
///
/// The decoder fills in lost frames, so the audio is as long as the
/// transmission was: 160 samples, 20 ms, for each frame that was sent.
///
/// ```
/// use dstar_gateway_core::VoiceFrame;
/// use stargazer::audio::DecodedAudio;
/// use stargazer::capture::FrameRecord;
///
/// let VoiceFrame { ambe, slow_data } = VoiceFrame::silence();
/// // The frames 1 and 2 got lost.
/// let frames = [0, 3].map(|seq| FrameRecord { seq, ambe, slow_data });
/// let audio = DecodedAudio::from_frames(&frames)?;
/// assert_eq!((audio.pcm().len(), audio.concealed_frames()), (4 * 160, 2));
/// # Ok::<(), stargazer::audio::AudioError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedAudio {
    pcm: Vec<i16>,
    concealed_frames: u64,
}

/// Why frames were not decoded.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// There are more samples than this system can address.
    #[error("the audio is too long for this system")]
    TooLong,
    /// There is not enough memory for the samples.
    #[error("no memory for the audio: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
}

impl DecodedAudio {
    /// Decode the frames of one transmission.
    ///
    /// A frame that came late or twice, or whose sequence byte is above 20, is
    /// decoded in the place where it came.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`], before anything is decoded, when there is no
    /// room for the samples.
    pub fn from_frames(frames: &[FrameRecord]) -> Result<Self, AudioError> {
        let expected = expected_frames(frames).ok_or(AudioError::TooLong)?;
        let samples = usize::try_from(expected)
            .ok()
            .and_then(|count| count.checked_mul(160))
            .ok_or(AudioError::TooLong)?;
        let mut decoder = AmbeDecoder::new();
        let mut pcm = Vec::new();
        pcm.try_reserve_exact(samples)
            .map_err(AudioError::Allocation)?;
        let mut concealed_frames: u64 = 0;
        let mut inference = GapInference::new();

        for frame in frames {
            for _ in 0..inference.missing_before(frame.seq) {
                pcm.extend_from_slice(&decoder.conceal_frame());
                concealed_frames += 1;
            }
            pcm.extend_from_slice(&decoder.decode_frame(&frame.ambe));
        }

        Ok(Self {
            pcm,
            concealed_frames,
        })
    }
    /// The samples, 8000 per second.
    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }
    /// How many lost frames the decoder filled in.
    #[must_use]
    pub const fn concealed_frames(&self) -> u64 {
        self.concealed_frames
    }
}

/// How many frames were sent: those received and those lost.
pub(crate) fn expected_frames(frames: &[FrameRecord]) -> Option<u64> {
    let received = u64::try_from(frames.len()).ok()?;
    let mut inference = GapInference::new();
    frames.iter().try_fold(received, |total, frame| {
        total.checked_add(u64::from(inference.missing_before(frame.seq)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::FrameRecord;

    fn rec(seq: u8) -> FrameRecord {
        FrameRecord {
            seq,
            ambe: [0u8; 9],
            slow_data: [0u8; 3],
        }
    }

    #[test]
    fn contiguous_frames_decode_to_160_samples_each() -> Result<(), Box<dyn std::error::Error>> {
        let out = DecodedAudio::from_frames(&[rec(0), rec(1), rec(2)])?;
        assert_eq!(out.pcm.len(), 3 * 160);
        assert_eq!(out.concealed_frames, 0);
        Ok(())
    }

    #[test]
    fn seq_gap_is_concealed_to_keep_the_timeline() -> Result<(), Box<dyn std::error::Error>> {
        // The frames 20 and 0 are missing.
        let out = DecodedAudio::from_frames(&[rec(18), rec(19), rec(1)])?;
        assert_eq!(out.pcm.len(), 5 * 160);
        assert_eq!(out.concealed_frames, 2);
        Ok(())
    }

    #[test]
    fn duplicate_seq_decodes_without_concealment() -> Result<(), Box<dyn std::error::Error>> {
        let out = DecodedAudio::from_frames(&[rec(3), rec(3)])?;
        assert_eq!(out.pcm.len(), 2 * 160);
        assert_eq!(out.concealed_frames, 0);
        Ok(())
    }

    #[test]
    fn out_of_alphabet_seq_decodes_without_concealment() -> Result<(), Box<dyn std::error::Error>> {
        let out = DecodedAudio::from_frames(&[rec(3), rec(200), rec(3), rec(255), rec(4)])?;
        assert_eq!(out.pcm.len(), 5 * 160);
        assert_eq!(out.concealed_frames, 0);
        Ok(())
    }

    #[test]
    fn empty_stream_is_empty_audio() -> Result<(), Box<dyn std::error::Error>> {
        let out = DecodedAudio::from_frames(&[])?;
        assert_eq!(out.pcm, Vec::<i16>::new());
        assert_eq!(out.concealed_frames, 0);
        Ok(())
    }
}
