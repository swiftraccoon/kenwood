// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Fades at both ends of a voice stream.

use std::f32::consts::PI;

use crate::pcm::PCM_FRAME_SAMPLES;

/// Samples of one fade: 10 ms at 8 kHz.
const FADE_SAMPLES: usize = 80;

/// Fades a stream of 20 ms frames in and out, so that neither end clicks.
///
/// The first 10 ms rise from silence and the last 10 ms fall to it, both along
/// a raised cosine. Only the end of the stream tells which frame is the last,
/// so the newest frame is held back until the next one arrives: the stream
/// comes out one frame, 20 ms, late.
///
/// ```
/// use mbelib_rs::StreamFade;
///
/// let mut fade = StreamFade::new();
/// assert_eq!(fade.push([1000; 160]), None);
/// let first = fade.push([1000; 160]).ok_or("the second frame releases it")?;
/// assert_eq!((first[0], first[159]), (0, 1000));
/// let last = fade.finish().ok_or("the end releases it")?;
/// assert_eq!((last[0], last[159]), (1000, 0));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct StreamFade {
    /// The newest frame. A stream holds one from its first frame to its end.
    held: Option<[i16; PCM_FRAME_SAMPLES]>,
}

impl StreamFade {
    /// Waits for the first frame of a stream.
    #[must_use]
    pub const fn new() -> Self {
        Self { held: None }
    }

    /// Takes the next frame of the stream and returns the one before it.
    pub fn push(
        &mut self,
        mut frame: [i16; PCM_FRAME_SAMPLES],
    ) -> Option<[i16; PCM_FRAME_SAMPLES]> {
        if self.held.is_none() {
            fade_in(&mut frame);
        }
        self.held.replace(frame)
    }

    /// Ends the stream and returns its last frame, or `None` for a stream
    /// without frames. The next frame begins a new stream.
    pub fn finish(&mut self) -> Option<[i16; PCM_FRAME_SAMPLES]> {
        let mut last = self.held.take()?;
        fade_out(&mut last);
        Some(last)
    }
}

fn fade_in(frame: &mut [i16; PCM_FRAME_SAMPLES]) {
    for (index, sample) in frame.iter_mut().take(FADE_SAMPLES).enumerate() {
        *sample = scale(*sample, 0.5_f32.mul_add(-half_wave(index), 0.5));
    }
}

fn fade_out(frame: &mut [i16; PCM_FRAME_SAMPLES]) {
    let end = frame.iter_mut().skip(PCM_FRAME_SAMPLES - FADE_SAMPLES);
    for (index, sample) in end.enumerate() {
        *sample = scale(*sample, 0.5_f32.mul_add(half_wave(index), 0.5));
    }
}

/// Half a cosine wave over the samples of a fade, from 1 down to -1.
#[expect(
    clippy::cast_precision_loss,
    reason = "numbers up to 80 are exact in f32"
)]
fn half_wave(index: usize) -> f32 {
    (PI * index as f32 / FADE_SAMPLES as f32).cos()
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a gain between 0 and 1 keeps the sample in the range of i16"
)]
fn scale(sample: i16, gain: f32) -> i16 {
    (f32::from(sample) * gain) as i16
}

#[cfg(test)]
mod tests {
    use super::{FADE_SAMPLES, StreamFade};
    use crate::pcm::PCM_FRAME_SAMPLES;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const LOUD: [i16; PCM_FRAME_SAMPLES] = [10_000; PCM_FRAME_SAMPLES];

    #[test]
    fn a_stream_keeps_its_length_and_its_middle() -> TestResult {
        let mut fade = StreamFade::new();
        assert_eq!(fade.push(LOUD), None, "the first frame waits");
        let first = fade.push([200; PCM_FRAME_SAMPLES]).ok_or("first frame")?;
        assert_eq!(
            fade.push([300; PCM_FRAME_SAMPLES]),
            Some([200; PCM_FRAME_SAMPLES]),
            "a frame in the middle is unchanged"
        );
        let last = fade.finish().ok_or("last frame")?;
        assert_eq!(fade.finish(), None, "nothing is left");

        let (rise, rest) = first.split_at(FADE_SAMPLES);
        assert_eq!(rise.first(), Some(&0), "the stream starts with silence");
        assert!(rise.is_sorted(), "the start never falls: {rise:?}");
        assert_eq!(rise.get(40), Some(&5000), "half way up after 5 ms");
        assert!(rest.iter().all(|&sample| sample == 10_000), "{rest:?}");

        let (before, fall) = last.split_at(PCM_FRAME_SAMPLES - FADE_SAMPLES);
        assert!(before.iter().all(|&sample| sample == 300), "{before:?}");
        assert!(
            fall.iter().rev().is_sorted(),
            "the end never rises: {fall:?}"
        );
        assert_eq!(fall.first(), Some(&300), "the end starts at full level");
        assert_eq!(fall.last(), Some(&0), "the stream ends with silence");
        Ok(())
    }

    #[test]
    fn a_stream_of_one_frame_has_both_fades() -> TestResult {
        let mut fade = StreamFade::new();
        assert_eq!(fade.push(LOUD), None, "the frame waits for the end");
        let only = fade.finish().ok_or("the frame")?;
        assert_eq!(only.first(), Some(&0), "it rises from silence");
        assert_eq!(only.get(FADE_SAMPLES), Some(&10_000), "to its full level");
        assert!(only.last().is_some_and(|&sample| sample < 10), "and falls");
        Ok(())
    }

    #[test]
    fn the_frame_after_the_end_begins_a_stream() -> TestResult {
        let mut fade = StreamFade::new();
        let _held = fade.push(LOUD);
        let _last = fade.finish();
        let _held = fade.push(LOUD);
        let first = fade.push(LOUD).ok_or("first frame of the second stream")?;
        assert_eq!(first.first(), Some(&0), "it rises from silence again");
        Ok(())
    }
}
