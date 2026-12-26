//! The voice recordings of both radios, in the folder `REC`.
//!
//! Menu 301 starts and stops a recording, and Menu 302 chooses the band. A
//! TM-D750 records only to the card in its main unit. Its user manual names the
//! format that a TH-D75 writes, which is unverified for a TM-D750.

use std::time::Duration;

use thiserror::Error;

#[cfg(test)]
mod tests;

/// Why a file is not read as a voice recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RecordingError {
    /// The file does not begin like a WAV file.
    #[error("this is no WAV file")]
    NotWav,
    /// The file is longer or shorter than its header says.
    #[error("the WAV file has {found} bytes, but its header says {expected}")]
    Length {
        /// The bytes that the header names.
        expected: u64,
        /// The bytes of the file.
        found: usize,
    },
    /// A part of the file is damaged.
    #[error("the part of the WAV file at byte {offset} {problem}")]
    Damaged {
        /// Where the part begins.
        offset: usize,
        /// What is wrong with it.
        problem: &'static str,
    },
    /// The file says nothing about its sound, or it has none.
    #[error("the WAV file has no part `{part}`")]
    Missing {
        /// The name of the part: `fmt ` for the format or `data` for the sound.
        part: &'static str,
    },
    /// The sound is not in the form that the radio records.
    #[error(
        "the sound has {channels} channels with {sample_rate} samples per second and \
         {bits_per_sample} bits (format {format}); the radio records one channel with \
         16000 samples and 16 bits (format 1)"
    )]
    Format {
        /// The number for the kind of sound: 1 is plain samples.
        format: u16,
        /// Channels.
        channels: u16,
        /// Samples per second and channel.
        sample_rate: u32,
        /// Bits per sample.
        bits_per_sample: u16,
    },
}

/// A voice recording: a WAV file with one channel, 16,000 samples per second
/// and 16 bits per sample.
///
/// The radio writes up to 2 GB, about 18 hours, into a file and then goes on in
/// another one.
///
/// ```no_run
/// use kenwood_card::recording::Recording;
///
/// let file = std::fs::read("recording.wav")?;
/// let recording = Recording::parse(&file)?;
/// let loudest = recording.samples().map(i16::unsigned_abs).max();
/// println!("{:?}, loudest sample {loudest:?}", recording.duration());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recording<'a> {
    /// The samples, the lower byte of each first.
    samples: &'a [[u8; 2]],
}

impl<'a> Recording<'a> {
    /// Samples per second.
    pub const SAMPLE_RATE: u32 = 16_000;

    /// Read a file. The samples stay in it.
    ///
    /// # Errors
    ///
    /// Returns [`RecordingError::NotWav`] for another kind of file,
    /// [`RecordingError::Length`] and [`RecordingError::Damaged`] for one that
    /// is cut or changed, [`RecordingError::Missing`] for one without a format
    /// or sound, and [`RecordingError::Format`] for sound in another form than
    /// that of the radios.
    pub fn parse(file: &'a [u8]) -> Result<Self, RecordingError> {
        let (length, mut rest) = file
            .strip_prefix(b"RIFF")
            .and_then(<[u8]>::split_first_chunk::<4>)
            .ok_or(RecordingError::NotWav)?;
        // The length does not count the eight bytes up to here.
        let expected = u64::from(u32::from_le_bytes(*length)) + 8;
        if u64::try_from(file.len()) != Ok(expected) {
            return Err(RecordingError::Length {
                expected,
                found: file.len(),
            });
        }
        rest = rest.strip_prefix(b"WAVE").ok_or(RecordingError::NotWav)?;

        let (mut format, mut sound) = (None, None);
        while !rest.is_empty() {
            let offset = file.len() - rest.len();
            let (part, after) = Part::split(offset, rest)?;
            rest = after;
            let kept = match &part.name {
                b"fmt " => &mut format,
                b"data" => &mut sound,
                _ => continue,
            };
            if kept.replace(part).is_some() {
                return Err(part.damaged("is there twice"));
            }
        }
        let format: Part<'_> = format.ok_or(RecordingError::Missing { part: "fmt " })?;
        format.check_format()?;
        let sound: Part<'_> = sound.ok_or(RecordingError::Missing { part: "data" })?;
        let (samples, half) = sound.content.as_chunks::<2>();
        if !half.is_empty() {
            return Err(sound.damaged("ends within a sample"));
        }
        Ok(Self { samples })
    }

    /// The samples, from the first to the last.
    pub fn samples(&self) -> impl ExactSizeIterator<Item = i16> + use<'a> {
        self.samples
            .iter()
            .map(|sample| i16::from_le_bytes(*sample))
    }

    /// How long the recording is.
    #[must_use]
    pub fn duration(&self) -> Duration {
        let samples = u64::try_from(self.samples.len()).unwrap_or(u64::MAX);
        let rate = u64::from(Self::SAMPLE_RATE);
        let nanoseconds = samples % rate * (1_000_000_000 / rate);
        Duration::from_secs(samples / rate) + Duration::from_nanos(nanoseconds)
    }
}

/// A part of a WAV file, which has a name and a length.
#[derive(Debug, Clone, Copy)]
struct Part<'a> {
    name: [u8; 4],
    /// Where it begins in the file.
    offset: usize,
    content: &'a [u8],
}

impl<'a> Part<'a> {
    /// Take the part at `offset`, with which `rest` begins, and what follows it.
    fn split(offset: usize, rest: &'a [u8]) -> Result<(Self, &'a [u8]), RecordingError> {
        let cut = RecordingError::Damaged {
            offset,
            problem: "is cut",
        };
        let (name, rest) = rest.split_first_chunk::<4>().ok_or(cut)?;
        let (length, rest) = rest.split_first_chunk::<4>().ok_or(cut)?;
        let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| cut)?;
        let (content, rest) = rest.split_at_checked(length).ok_or(cut)?;
        // One more byte follows a part of odd length.
        let (_, rest) = rest.split_at_checked(length % 2).ok_or(cut)?;
        let part = Self {
            name: *name,
            offset,
            content,
        };
        Ok((part, rest))
    }

    const fn damaged(self, problem: &'static str) -> RecordingError {
        RecordingError::Damaged {
            offset: self.offset,
            problem,
        }
    }

    /// Refuse a format part that names other sound than the radio records.
    fn check_format(self) -> Result<(), RecordingError> {
        let short = |at: usize| Some(u16::from_le_bytes(*self.content.get(at..)?.first_chunk()?));
        let long = |at: usize| Some(u32::from_le_bytes(*self.content.get(at..)?.first_chunk()?));
        let cut = self.damaged("is too short for a format");
        let format = short(0).ok_or(cut)?;
        let channels = short(2).ok_or(cut)?;
        let sample_rate = long(4).ok_or(cut)?;
        let bytes_per_second = long(8).ok_or(cut)?;
        let bytes_per_sample = short(12).ok_or(cut)?;
        let bits_per_sample = short(14).ok_or(cut)?;
        if (format, channels, sample_rate, bits_per_sample) != (1, 1, Recording::SAMPLE_RATE, 16) {
            return Err(RecordingError::Format {
                format,
                channels,
                sample_rate,
                bits_per_sample,
            });
        }
        if (bytes_per_second, bytes_per_sample) != (2 * Recording::SAMPLE_RATE, 2) {
            return Err(self.damaged("contradicts itself"));
        }
        Ok(())
    }
}
