// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! What can go wrong with audio devices, files and transmissions, in the words
//! that the window shows.

use std::error::Error;
use std::fmt;
use std::io;

use aprs::dprs::DprsSourceError;

use super::wav::WavError;

/// Whether a device records or plays.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Direction {
    Input,
    Output,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
        })
    }
}

/// Why an audio device cannot be used.
#[derive(Debug)]
pub(crate) enum DeviceError {
    Missing(Direction),
    NamedMissing { direction: Direction, name: String },
    Enumerate(cpal::Error),
    Name(cpal::Error),
    Configuration(cpal::Error),
    Format(Direction, cpal::SampleFormat),
    Geometry { channels: u16, rate: u32 },
    Build(cpal::Error),
    Play(cpal::Error),
    Resampler(rubato::ResamplerConstructionError),
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(direction) => write!(
                f,
                "there is no {direction} device; connect one and select it in the settings"
            ),
            Self::NamedMissing { direction, name } => write!(
                f,
                "the {direction} device {name} is not there; select another one"
            ),
            Self::Enumerate(error) => write!(f, "the audio devices cannot be listed: {error}"),
            Self::Name(error) => write!(f, "an audio device does not tell its name: {error}"),
            Self::Configuration(error) => {
                write!(f, "an audio device does not tell its formats: {error}")
            }
            Self::Format(direction, format) => write!(
                f,
                "the {direction} device has only samples such as {format}; f32, i16 and u16 work"
            ),
            Self::Geometry { channels, rate } => write!(
                f,
                "an audio device has {channels} channels at {rate} Hz; \
                 1 to 8 channels at 8000 to 192000 Hz work"
            ),
            Self::Build(error) => write!(f, "an audio device cannot be opened: {error}"),
            Self::Play(error) => write!(f, "an audio device cannot be started: {error}"),
            Self::Resampler(error) => write!(f, "the sample rate cannot be converted: {error}"),
        }
    }
}

impl Error for DeviceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Enumerate(error)
            | Self::Name(error)
            | Self::Configuration(error)
            | Self::Build(error)
            | Self::Play(error) => Some(error),
            Self::Resampler(error) => Some(error),
            Self::Missing(_)
            | Self::NamedMissing { .. }
            | Self::Format(..)
            | Self::Geometry { .. } => None,
        }
    }
}

/// Why something with audio did not work.
#[derive(Debug)]
pub(crate) enum AudioError {
    /// 256 commands wait for the audio thread.
    QueueFull,
    /// The audio thread has ended.
    WorkerStopped,
    /// The audio thread was still at work when the program ended.
    Unfinished,
    /// The audio thread has panicked.
    Panicked,
    /// There is no link to transmit on.
    NotConnected,
    /// The session has not taken the end of the last transmission yet.
    TxEnding,
    /// 32 commands wait for the session.
    SessionBusy,
    /// No input device is open, so there is nothing to send.
    NoMicrophone,
    /// No output device is open to play a file.
    NoSpeaker,
    /// Another transmission is under way.
    AlreadyTransmitting,
    /// This many samples did not fit into the speaker buffer.
    SpeakerOverflow(usize),
    /// This many samples did not fit into the microphone buffer.
    CaptureOverflow(u64),
    /// A device failed while it was in use.
    Stream(cpal::Error),
    /// This many errors came before the window took them, and were dropped.
    DiagnosticOverflow(u64),
    /// A WAV file cannot be played or sent.
    Wav(WavError),
    /// The samples of the microphone or of the decoder cannot be resampled.
    Resample(rubato::ResampleError),
    /// The encoder does not take a sample of the microphone or of a file.
    Pcm(mbelib_rs::PcmError),
    /// A device cannot be opened.
    Device(DeviceError),
    /// A sample or the end of a recording was not written.
    Recording(hound::Error),
    /// The file of a recording was not created or synced.
    Io(io::Error),
    /// The callsign cannot be the source of a D-PRS sentence.
    Gps(DprsSourceError),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull => f.write_str("the audio is busy; try again"),
            Self::WorkerStopped => f.write_str("the audio has stopped; start Sextant again"),
            Self::Unfinished => f.write_str(
                "a sound device or the disk does not answer; a recording may lack its end",
            ),
            Self::Panicked => {
                f.write_str("the audio ended with a fault; a recording may lack its end")
            }
            Self::NotConnected => f.write_str("not linked; link before you transmit"),
            Self::TxEnding => f.write_str("the last transmission is still ending; try again"),
            Self::SessionBusy => f.write_str("the link does not keep up; nothing more is sent"),
            Self::NoMicrophone => {
                f.write_str("no microphone is open; connect one and select it in the settings")
            }
            Self::NoSpeaker => {
                f.write_str("no speaker is open; connect one and select it in the settings")
            }
            Self::AlreadyTransmitting => f.write_str("already transmitting; end that first"),
            Self::SpeakerOverflow(samples) => {
                write!(f, "speaker buffer full; {samples} samples lost")
            }
            Self::CaptureOverflow(samples) => {
                write!(f, "microphone buffer full; {samples} samples lost")
            }
            Self::Stream(error) => write!(f, "an audio device failed: {error}"),
            Self::DiagnosticOverflow(count) => {
                write!(f, "{count} earlier audio errors are not shown")
            }
            Self::Wav(error) => error.fmt(f),
            Self::Resample(error) => write!(f, "the sample rate cannot be converted: {error}"),
            Self::Pcm(error) => write!(f, "the audio cannot be sent: {error}"),
            Self::Device(error) => error.fmt(f),
            Self::Recording(error) => write!(f, "the recording failed: {error}"),
            Self::Io(error) => write!(f, "the file of the recording failed: {error}"),
            Self::Gps(error) => write!(f, "the beacon is not sent: {error}"),
        }
    }
}

impl Error for AudioError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Stream(error) => Some(error),
            Self::Wav(error) => Some(error),
            Self::Resample(error) => Some(error),
            Self::Pcm(error) => Some(error),
            Self::Device(error) => Some(error),
            Self::Recording(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Gps(error) => Some(error),
            _ => None,
        }
    }
}
