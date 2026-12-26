// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Voice frames of a reflector as sound.
//!
//! ```
//! use lodestar_core::{RxAudioPipeline, VoiceSequence};
//!
//! let audio = RxAudioPipeline::new();
//! audio.start_stream();
//!
//! // 9 bytes of AMBE voice, here silence, and 3 bytes of slow data.
//! let mut frame = dstar_gateway_core::AMBE_SILENCE.to_vec();
//! frame.extend([0; 3]);
//!
//! let mut samples = audio.push_voice(VoiceSequence::ZERO, frame)?;
//! let end = audio.end_stream()?;
//! samples.extend(end.tail_pcm);
//! assert_eq!(samples.len(), 160, "20 ms at 8000 samples per second");
//! assert_eq!(end.stats.received, 1);
//! # Ok::<(), lodestar_core::RxAudioError>(())
//! ```
//!
//! [`mbelib_rs`] decodes the voice, fills the gaps and improves the sound.

use std::sync::{Arc, Mutex};

use dstar_gateway_core::{FrameArrival, FrameOrder, VoiceFrame};
use mbelib_rs::enhance_live::{LiveWaveEnhancer, LiveWaveStream};
use mbelib_rs::{AmbeDecoder, PCM_FRAME_SAMPLES, StreamFade};

use crate::VoiceSequence;

/// Counts of a stream. A count stops at 4294967295.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct RxStreamStats {
    /// Frames that came in and were decoded.
    pub received: u32,
    /// Frames that never came.
    pub lost: u32,
    /// Frames that came after the ones that follow them. They are not played.
    pub late: u32,
}

/// What is left at the end of a stream.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RxStreamEnd {
    /// The last samples, with a fade-out of 10 ms at their end. Empty for a
    /// stream without frames.
    pub tail_pcm: Vec<i16>,
    /// The counts of the stream.
    pub stats: RxStreamStats,
}

/// Why there is no sound for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum RxAudioError {
    /// The frame does not have 12 bytes.
    #[error("voice frame must have 12 bytes, got {actual}")]
    WrongVoiceLength {
        /// Length of the frame in bytes.
        actual: u32,
    },
    /// A call before this one crashed. Start a new stream to go on.
    #[error("audio state is unavailable; start a new stream before processing")]
    StateUnavailable,
}

struct PipelineInner {
    decoder: AmbeDecoder,
    enhancement: LiveWaveStream,
    order: FrameOrder,
    stats: RxStreamStats,
    fade: StreamFade,
}

impl PipelineInner {
    fn new(enhancement: LiveWaveStream) -> Self {
        Self {
            decoder: AmbeDecoder::new(),
            enhancement,
            order: FrameOrder::new(),
            stats: RxStreamStats::default(),
            fade: StreamFade::new(),
        }
    }

    /// Pass a frame through the enhancer and the fades, and append the frame that
    /// comes out of them to `out`.
    fn enhance(&mut self, pcm: &[i16; PCM_FRAME_SAMPLES], out: &mut Vec<i16>) {
        let enhanced = self.enhancement.push(pcm);
        let faded = enhanced.and_then(|frame| self.fade.push(frame));
        out.extend(faded.into_iter().flatten());
    }

    /// End the stream with the frames that are still in the enhancer and the
    /// fades.
    fn finish(self) -> RxStreamEnd {
        let Self {
            enhancement,
            mut fade,
            stats,
            ..
        } = self;
        let mut tail_pcm = Vec::new();
        for frame in enhancement.finish() {
            tail_pcm.extend(fade.push(frame).into_iter().flatten());
        }
        tail_pcm.extend(fade.finish().into_iter().flatten());
        RxStreamEnd { tail_pcm, stats }
    }
}

/// Turns the voice frames of a reflector into sound, one stream at a time.
///
/// The sound has 8000 samples per second and one channel. It is improved, fades
/// in and out, and comes out 4 frames (80 ms) late.
///
/// Start a stream for each `VoiceStart`, push each `VoiceFrame`, and end the
/// stream at `VoiceEnd`. Each call works on the thread that makes it.
#[derive(uniffi::Object)]
pub struct RxAudioPipeline {
    enhancer: LiveWaveEnhancer,
    inner: Mutex<PipelineInner>,
}

impl std::fmt::Debug for RxAudioPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RxAudioPipeline").finish_non_exhaustive()
    }
}

#[uniffi::export]
impl RxAudioPipeline {
    /// Make a pipeline without a stream.
    ///
    /// This reads the weights of the enhancer, about 3 MB. Make one pipeline and
    /// use it for all streams.
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        let enhancer = LiveWaveEnhancer::new();
        let inner = Mutex::new(PipelineInner::new(enhancer.stream()));
        Arc::new(Self { enhancer, inner })
    }

    /// Begin a new stream. What is left of the one before is dropped.
    pub fn start_stream(&self) {
        let fresh = self.fresh_inner();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = fresh;
        self.inner.clear_poison();
        drop(guard);
    }

    /// Take the next voice frame and return the samples that are ready to play.
    ///
    /// `voice_bytes` are the 12 bytes of a `VoiceFrame`, and `seq` is its place
    /// from 0 to 20. In Swift, a higher number throws an error of the bindings.
    ///
    /// - The first 4 frames of a stream return nothing. After them, each frame
    ///   returns 160 samples.
    /// - Up to 10 lost frames in a row are filled, which returns 160 more samples
    ///   for each. A longer gap is not filled.
    /// - A frame that comes after the ones that follow it is dropped and returns
    ///   nothing.
    ///
    /// # Errors
    ///
    /// - `WrongVoiceLength`: the frame does not have 12 bytes. The stream goes on
    ///   as if it had not come.
    /// - `StateUnavailable`: a call before this one crashed. Start a new stream.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI passes bytes as an owned vector"
    )]
    pub fn push_voice(
        &self,
        seq: VoiceSequence,
        voice_bytes: Vec<u8>,
    ) -> Result<Vec<i16>, RxAudioError> {
        let Some(&bytes) = voice_bytes.as_array() else {
            return Err(RxAudioError::WrongVoiceLength {
                actual: u32::try_from(voice_bytes.len()).unwrap_or(u32::MAX),
            });
        };
        let frame = VoiceFrame::from_bytes(bytes);
        let mut out = Vec::new();
        let mut inner = self.lock()?;
        let arrival = inner.order.observe(seq.core());
        if arrival == FrameArrival::Late {
            inner.stats.late = inner.stats.late.saturating_add(1);
            return Ok(out);
        }
        inner.stats.lost = inner
            .stats
            .lost
            .saturating_add(u32::from(arrival.missing()));
        for _ in 0..arrival.concealed() {
            let pcm = inner.decoder.conceal_frame();
            inner.enhance(&pcm, &mut out);
        }
        let pcm = inner.decoder.decode_frame(&frame.ambe);
        inner.enhance(&pcm, &mut out);
        inner.stats.received = inner.stats.received.saturating_add(1);
        drop(inner);
        Ok(out)
    }

    /// End the stream and return the last samples and the counts.
    ///
    /// # Errors
    ///
    /// `StateUnavailable`: a call before this one crashed. Start a new stream.
    pub fn end_stream(&self) -> Result<RxStreamEnd, RxAudioError> {
        let fresh = self.fresh_inner();
        let ended = std::mem::replace(&mut *self.lock()?, fresh);
        Ok(ended.finish())
    }
}

impl RxAudioPipeline {
    fn fresh_inner(&self) -> PipelineInner {
        PipelineInner::new(self.enhancer.stream())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, PipelineInner>, RxAudioError> {
        self.inner
            .lock()
            .map_err(|_| RxAudioError::StateUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use mbelib_rs::enhance_live::LiveWaveEnhancer;
    use mbelib_rs::{AmbeDecoder, StreamFade};

    use super::{PCM_FRAME_SAMPLES, RxAudioError, RxAudioPipeline, RxStreamStats, VoiceFrame};
    use crate::VoiceSequence;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const TONE_FRAME: [u8; 9] = [0xD2, 0x4B, 0x28, 0xB2, 0x57, 0x44, 0xE4, 0x08, 0x1C];

    /// A voice frame of silence without slow data.
    fn silence_frame() -> Vec<u8> {
        voice_frame(dstar_gateway_core::AMBE_SILENCE)
    }

    fn voice_frame(ambe: [u8; 9]) -> Vec<u8> {
        let slow_data = [0; 3];
        VoiceFrame { ambe, slow_data }.to_bytes().to_vec()
    }

    fn run_tone_stream(
        pipeline: &RxAudioPipeline,
        frame_count: u8,
    ) -> Result<Vec<i16>, Box<dyn std::error::Error>> {
        pipeline.start_stream();
        let mut output = Vec::new();
        for seq in 0..frame_count {
            output.extend(
                pipeline.push_voice(VoiceSequence::new(seq % 21)?, voice_frame(TONE_FRAME))?,
            );
        }
        output.extend(pipeline.end_stream()?.tail_pcm);
        Ok(output)
    }

    /// The same tone through the decoder, the enhancer and the fades, one after
    /// the other.
    fn expected_enhanced_tone(frame_count: usize) -> Result<Vec<i16>, Box<dyn std::error::Error>> {
        let mut decoder = AmbeDecoder::new();
        let mut stream = LiveWaveEnhancer::new().stream();
        let mut enhanced = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            enhanced.extend(stream.push(&decoder.decode_frame(&TONE_FRAME)));
        }
        enhanced.extend(stream.finish());
        let mut fade = StreamFade::new();
        let mut expected = Vec::with_capacity(frame_count * PCM_FRAME_SAMPLES);
        for frame in enhanced {
            expected.extend(fade.push(frame).into_iter().flatten());
        }
        expected.extend(fade.finish().ok_or("a tone without frames")?);
        Ok(expected)
    }

    #[test]
    fn frames_come_out_improved_and_four_frames_late() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        let mut pcm = Vec::new();
        for seq in 0_u8..6 {
            let ready = p.push_voice(VoiceSequence::new(seq)?, voice_frame(TONE_FRAME))?;
            let frames = usize::from(seq >= 4);
            assert_eq!(
                ready.len(),
                frames * PCM_FRAME_SAMPLES,
                "output is four frames late, at frame {seq}"
            );
            pcm.extend(ready);
        }
        let end = p.end_stream()?;
        pcm.extend_from_slice(&end.tail_pcm);
        assert_eq!(
            pcm.len(),
            6 * PCM_FRAME_SAMPLES,
            "one PCM frame for every voice frame"
        );
        assert_eq!(pcm, expected_enhanced_tone(6)?, "the enhanced tone");
        assert_eq!(end.stats.received, 6, "frames from the wire");
        assert_eq!(end.stats.lost, 0, "no gap in the sequence");
        Ok(())
    }

    #[test]
    fn a_stream_has_nothing_of_the_one_before() -> TestResult {
        let p = RxAudioPipeline::new();
        let first = run_tone_stream(&p, 5)?;
        let second = run_tone_stream(&p, 5)?;
        assert_eq!(first, second, "the same frames give the same sound");
        Ok(())
    }

    #[test]
    fn nothing_is_left_after_the_end_of_a_stream() -> TestResult {
        let p = RxAudioPipeline::new();
        let _pcm = run_tone_stream(&p, 5)?;
        let idle = p.end_stream()?;
        assert!(idle.tail_pcm.is_empty(), "{} samples", idle.tail_pcm.len());
        assert_eq!(idle.stats, RxStreamStats::default(), "counters");
        Ok(())
    }

    #[test]
    fn a_small_gap_is_filled() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        drop(p.push_voice(VoiceSequence::ZERO, silence_frame())?);
        // The frames 1 and 2 are missing.
        let mut out = p.push_voice(VoiceSequence::new(3)?, silence_frame())?;
        let end = p.end_stream()?;
        out.extend_from_slice(&end.tail_pcm);
        assert_eq!(
            out.len(),
            4 * PCM_FRAME_SAMPLES,
            "two received and two filled frames"
        );
        assert_eq!(end.stats.lost, 2);
        assert_eq!(end.stats.received, 2);
        Ok(())
    }

    #[test]
    fn a_late_frame_is_dropped() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        drop(p.push_voice(VoiceSequence::ZERO, silence_frame())?);
        drop(p.push_voice(VoiceSequence::new(1)?, silence_frame())?);
        assert!(
            p.push_voice(VoiceSequence::ZERO, silence_frame())?
                .is_empty(),
            "a late frame is not played"
        );
        let end = p.end_stream()?;
        assert_eq!(
            end.tail_pcm.len(),
            2 * PCM_FRAME_SAMPLES,
            "the late frame adds nothing"
        );
        assert_eq!(end.stats.late, 1);
        Ok(())
    }

    #[test]
    fn a_long_gap_is_not_filled() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        drop(p.push_voice(VoiceSequence::ZERO, silence_frame())?);
        // 14 missing frames are more than the pipeline fills.
        let mut out = p.push_voice(VoiceSequence::new(15)?, silence_frame())?;
        let end = p.end_stream()?;
        out.extend_from_slice(&end.tail_pcm);
        assert_eq!(
            out.len(),
            2 * PCM_FRAME_SAMPLES,
            "only the two received frames"
        );
        assert_eq!(end.stats.lost, 14);
        Ok(())
    }

    #[test]
    fn a_refused_frame_changes_nothing() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        drop(p.push_voice(VoiceSequence::ZERO, voice_frame(TONE_FRAME))?);
        for raw in [21, 0x40, 255] {
            assert!(
                VoiceSequence::new(raw).is_err(),
                "{raw} is no place of a frame"
            );
        }
        for length in [0, 5, 11, 13] {
            let result = p.push_voice(VoiceSequence::new(1)?, vec![0; length]);
            assert!(
                matches!(result, Err(RxAudioError::WrongVoiceLength { .. })),
                "{length} bytes: {result:?}"
            );
        }
        let mut actual = p.push_voice(VoiceSequence::new(1)?, voice_frame(TONE_FRAME))?;
        let end = p.end_stream()?;
        actual.extend(end.tail_pcm);
        assert_eq!(actual, run_tone_stream(&RxAudioPipeline::new(), 2)?);
        assert_eq!(end.stats.received, 2);
        assert_eq!(end.stats.lost, 0);
        Ok(())
    }

    #[test]
    fn a_frame_of_a_wrong_length_is_not_counted() -> TestResult {
        let p = RxAudioPipeline::new();
        p.start_stream();
        let result = p.push_voice(VoiceSequence::ZERO, vec![0u8; 5]);
        assert!(
            matches!(result, Err(RxAudioError::WrongVoiceLength { actual: 5 })),
            "{result:?}"
        );
        let end = p.end_stream()?;
        assert_eq!(end.stats.received, 0);
        Ok(())
    }

    #[test]
    fn a_new_stream_works_after_a_crash() -> TestResult {
        let pipeline = RxAudioPipeline::new();
        let interrupted = pipeline.clone();
        let worker = std::thread::spawn(move || -> Result<(), String> {
            let _guard = interrupted
                .inner
                .lock()
                .map_err(|error| error.to_string())?;
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(worker.join().is_err(), "the thread did not crash");
        assert_eq!(
            pipeline.push_voice(VoiceSequence::ZERO, silence_frame()),
            Err(RxAudioError::StateUnavailable)
        );
        assert_eq!(pipeline.end_stream(), Err(RxAudioError::StateUnavailable));
        pipeline.start_stream();
        drop(pipeline.push_voice(VoiceSequence::ZERO, silence_frame())?);
        assert_eq!(pipeline.end_stream()?.stats.received, 1);
        Ok(())
    }
}
