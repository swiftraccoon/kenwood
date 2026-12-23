// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Reads WAV files step by step, for the speaker and for transmissions.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use mbelib_rs::sample_to_f32;
use rubato::Resampler as _;

use super::Resampler;

/// The largest file: 64 MiB.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The longest file, in seconds.
const MAX_DURATION_SECONDS: u64 = 300;
/// Samples of a channel that are read and resampled at once.
const INPUT_CHUNK: usize = 1024;

/// How far a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileProgress {
    remaining: Duration,
    total: Duration,
}

impl FileProgress {
    /// Time to its end.
    pub(crate) const fn remaining(self) -> Duration {
        self.remaining
    }
    /// Its length.
    pub(crate) const fn total(self) -> Duration {
        self.total
    }
}

fn sample_duration(samples: u64, rate: NonZeroU32) -> Duration {
    let rate = u64::from(rate.get());
    Duration::from_secs(samples / rate)
        + Duration::from_nanos((samples % rate) * 1_000_000_000 / rate)
}

/// Why a WAV file cannot be played or transmitted.
#[derive(Debug)]
pub(crate) enum WavError {
    /// It cannot be opened.
    Io(io::Error),
    /// It has more than 64 MiB or five minutes.
    Limit,
    /// It has another format than 16-bit integers in 1 to 8 channels at 8000
    /// to 192000 Hz.
    Format(hound::WavSpec),
    /// It ends before the last channel of a sample.
    PartialFrame,
    /// Its header or a sample cannot be read.
    Decode(hound::Error),
    /// There is no resampler for its rate.
    Resampler(rubato::ResamplerConstructionError),
    /// Its samples cannot be resampled.
    Resample(rubato::ResampleError),
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the WAV file cannot be read: {error}"),
            Self::Limit => f.write_str("the WAV file has more than 64 MiB or five minutes"),
            Self::Format(hound::WavSpec {
                channels,
                sample_rate,
                bits_per_sample,
                sample_format,
            }) => write!(
                f,
                "the WAV file has {bits_per_sample}-bit {sample_format:?} samples, {channels} \
                 channels and {sample_rate} Hz; 16-bit Int, 1 to 8 and 8000 to 192000 work"
            ),
            Self::PartialFrame => f.write_str("the WAV file ends between two channels"),
            Self::Decode(error) => write!(f, "the WAV file cannot be decoded: {error}"),
            Self::Resampler(error) => write!(f, "the sample rate cannot be converted: {error}"),
            Self::Resample(error) => write!(f, "the sample rate cannot be converted: {error}"),
        }
    }
}

impl Error for WavError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Decode(error) => Some(error),
            Self::Resampler(error) => Some(error),
            Self::Resample(error) => Some(error),
            Self::Limit | Self::Format(_) | Self::PartialFrame => None,
        }
    }
}

/// An open WAV file, whose samples come out at another rate and in one channel,
/// the mean of all.
///
/// The output has `input samples * output_rate / input rate` samples, rounded
/// down. The delay of the resampler is taken off at the beginning, and zeros
/// follow the file so that its end comes out.
pub(super) struct WavStream<R: Read = BufReader<File>> {
    samples: hound::WavIntoSamples<R, i16>,
    channels: u16,
    input_remaining: u32,
    output_remaining: u64,
    output_total: u64,
    output_rate: NonZeroU32,
    resampler: Option<Resampler>,
    startup_delay: usize,
    pending: VecDeque<f32>,
}

impl WavStream {
    /// Opens a file and checks its header. Its samples are read later.
    ///
    /// # Errors
    ///
    /// The file cannot be read, is too large or has a format that does not
    /// work.
    pub(super) fn open(path: &Path, output_rate: u32) -> Result<Self, WavError> {
        let file = File::open(path).map_err(WavError::Io)?;
        if file.metadata().map_err(WavError::Io)?.len() > MAX_FILE_BYTES {
            return Err(WavError::Limit);
        }
        Self::from_reader(
            hound::WavReader::new(BufReader::new(file)).map_err(WavError::Decode)?,
            output_rate,
        )
    }
}

impl<R: Read> WavStream<R> {
    fn from_reader(reader: hound::WavReader<R>, output_rate: u32) -> Result<Self, WavError> {
        let spec = reader.spec();
        if spec.sample_format != hound::SampleFormat::Int
            || spec.bits_per_sample != 16
            || !(1..=8).contains(&spec.channels)
            || !(8_000..=192_000).contains(&spec.sample_rate)
            || !(8_000..=192_000).contains(&output_rate)
        {
            return Err(WavError::Format(spec));
        }
        if !reader.len().is_multiple_of(u32::from(spec.channels)) {
            return Err(WavError::PartialFrame);
        }
        let duration = reader.duration();
        if u64::from(duration) > MAX_DURATION_SECONDS * u64::from(spec.sample_rate) {
            return Err(WavError::Limit);
        }
        let resampler = if spec.sample_rate == output_rate {
            None
        } else {
            Some(
                Resampler::new(spec.sample_rate, output_rate, INPUT_CHUNK)
                    .map_err(WavError::Resampler)?,
            )
        };
        let startup_delay = resampler.as_ref().map_or(0, |rs| rs.inner.output_delay());
        let output_total =
            u64::from(duration) * u64::from(output_rate) / u64::from(spec.sample_rate);
        Ok(Self {
            samples: reader.into_samples(),
            channels: spec.channels,
            input_remaining: duration,
            output_remaining: output_total,
            output_total,
            output_rate: NonZeroU32::new(output_rate).ok_or(WavError::Format(spec))?,
            resampler,
            startup_delay,
            pending: VecDeque::new(),
        })
    }

    /// How far the output is.
    pub(super) fn progress(&self) -> FileProgress {
        FileProgress {
            remaining: sample_duration(self.output_remaining, self.output_rate),
            total: sample_duration(self.output_total, self.output_rate),
        }
    }

    /// The next `count` samples, at most 3840, which are 20 ms at the highest
    /// rate. The last ones are fewer, and then the result is empty.
    ///
    /// # Errors
    ///
    /// The file cannot be read further.
    pub(super) fn next_samples(&mut self, count: usize) -> Result<Vec<f32>, WavError> {
        let count = count.min(192_000 / 50);
        let mut output = Vec::with_capacity(count);
        while output.len() < count && self.output_remaining > 0 {
            if let Some(sample) = self.pending.pop_front() {
                output.push(sample);
                self.output_remaining -= 1;
            } else {
                self.refill()?;
            }
        }
        Ok(output)
    }

    /// Reads and resamples the next [`INPUT_CHUNK`] samples of the file.
    fn refill(&mut self) -> Result<(), WavError> {
        let mut input = [0.0; INPUT_CHUNK];
        for sample in &mut input {
            if self.input_remaining == 0 {
                break;
            }
            let mut sum = 0.0;
            for _ in 0..self.channels {
                let value = self.samples.next().ok_or(WavError::PartialFrame)?;
                sum += sample_to_f32(value.map_err(WavError::Decode)?);
            }
            *sample = sum / f32::from(self.channels);
            self.input_remaining -= 1;
        }
        if let Some(resampler) = self.resampler.as_mut() {
            let output = resampler.process(&input).map_err(WavError::Resample)?;
            let skip = self.startup_delay.min(output.len());
            self.startup_delay -= skip;
            self.pending.extend(output.into_iter().skip(skip));
        } else {
            self.pending.extend(input);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{WavError, WavStream};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn pcm(samples: &[i16], channels: u16, rate: u32) -> Result<Vec<u8>, hound::Error> {
        let mut bytes = Vec::new();
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(Cursor::new(&mut bytes), spec)?;
        for &sample in samples {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(bytes)
    }

    #[test]
    fn a_file_comes_out_in_its_full_length_and_in_one_channel() -> TestResult {
        let source: Vec<i16> = (0..48_000).flat_map(|_| [8192, 16_384]).collect();
        let bytes = pcm(&source, 2, 48_000)?;
        let mut stream = WavStream::from_reader(hound::WavReader::new(Cursor::new(bytes))?, 8000)?;
        let mut output = Vec::new();
        loop {
            let frame = stream.next_samples(160)?;
            assert!(frame.len() <= 160, "no more than was asked for");
            assert!(stream.pending.len() < 1024, "the file is read step by step");
            if frame.is_empty() {
                break;
            }
            output.extend(frame);
        }
        assert_eq!(output.len(), 8000, "one second at 8 kHz");
        let body = output.get(160..7840).ok_or("too short")?;
        assert!(
            body.iter().all(|sample| (*sample - 0.375).abs() < 0.002),
            "mean of both channels"
        );
        Ok(())
    }

    #[test]
    fn a_file_that_is_cut_off_or_has_another_format_is_an_error() -> TestResult {
        let mut truncated = pcm(&[1; 320], 1, 8000)?;
        truncated.truncate(truncated.len() - 2);
        let mut stream =
            WavStream::from_reader(hound::WavReader::new(Cursor::new(truncated))?, 8000)?;
        assert!(
            matches!(stream.next_samples(160), Err(WavError::Decode(_))),
            "the last sample is missing"
        );
        let bytes = pcm(&[1; 320], 1, 4000)?;
        assert!(
            matches!(
                WavStream::from_reader(hound::WavReader::new(Cursor::new(bytes))?, 8000),
                Err(WavError::Format(_))
            ),
            "4000 samples per second"
        );
        Ok(())
    }

    #[test]
    fn progress_counts_down_while_a_file_is_read_step_by_step() -> TestResult {
        let bytes = pcm(&[1; 8000], 1, 8000)?;
        let mut stream = WavStream::from_reader(hound::WavReader::new(Cursor::new(bytes))?, 8000)?;
        assert_eq!(
            stream.progress().remaining(),
            std::time::Duration::from_secs(1),
            "at the beginning"
        );
        assert_eq!(stream.next_samples(160)?.len(), 160, "the first frame");
        assert_eq!(
            stream.progress().remaining(),
            std::time::Duration::from_millis(980),
            "after one frame"
        );
        assert_eq!(stream.input_remaining, 6976, "samples not read yet");
        drop(stream);
        let empty = pcm(&[], 1, 8000)?;
        let mut stream = WavStream::from_reader(hound::WavReader::new(Cursor::new(empty))?, 8000)?;
        assert!(stream.next_samples(160)?.is_empty(), "an empty file");
        Ok(())
    }
}
