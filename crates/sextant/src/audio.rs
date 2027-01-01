// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The audio thread: microphone, speaker, WAV files and the voice codec.
//!
//! It opens an input and an output device, each of which works without the
//! other, takes [`AudioCommand`]s and reports with [`AudioStatus`]. Then it
//! repeats this every 5 ms:
//!
//! - Received frames are decoded, enhanced if the operator wants that
//!   ([`RxTailRouter`]), faded at both ends of a transmission, and resampled
//!   for the speaker. A recording takes them before the resampling.
//! - During a transmission, 20 ms of the microphone or of a file are resampled
//!   to 8 kHz and encoded, or a frame of silence is taken. It goes to the
//!   session together with a part of the slow data.
//! - A WAV file is played on this computer.
//!
//! The devices call back on threads of their own. A buffer of one second lies
//! between them and this thread for each direction.
//!
//! `rubato` limits the bandwidth while it resamples, so no other filter is
//! needed against aliasing.

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use aprs::PositionReport;
use aprs::dprs::{DprsSource, DprsSourceError};
use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use dstar_gateway_core::slowdata::{self, SlowDataBlock, SlowDataTextMessage};
use dstar_gateway_core::types::{FrameSequence, RoutingCallsign};
use dstar_gateway_core::voice::VoiceFrame;
use durable_file::Access;
use mbelib_rs::enhance_live::{LiveWaveEnhancer, LiveWaveStream};
use mbelib_rs::{
    AmbeDecoder, AmbeEncoder, PcmError, PcmFrame, StreamFade, sample_to_f32, sample_to_i16,
};
use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use rubato::audioadapter::Adapter as _;
use rubato::audioadapter_buffers::direct::SequentialSlice;
use rubato::{
    Async, FixedAsync, Resampler as _, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use tokio::sync::mpsc as tokio_mpsc;
use tracing::{error, info};

use crate::audio::control::AudioControl;
pub(crate) use crate::audio::control::{AudioMailbox, AudioThread};
use crate::audio::error::{AudioError, DeviceError, Direction};
use crate::audio::wav::WavStream;
use crate::geo;
use crate::session::SessionCommand;

#[cfg(test)]
pub(crate) mod computer;
mod control;
mod error;
mod wav;

/// Samples per second of the codec.
const AMBE_SAMPLE_RATE: u32 = 8000;
/// Samples of a codec frame: 20 ms.
const AMBE_FRAME_SAMPLES: usize = mbelib_rs::PCM_FRAME_SAMPLES;

/// The time of one codec frame.
const FRAME_TIME: Duration = Duration::from_millis(20);

/// Frames of an [`AudioCommand::TransmitSilence`]: two seconds.
const SILENCE_FRAMES: u32 = 100;

/// The audio of one codec frame.
type Frame = [i16; AMBE_FRAME_SAMPLES];

/// Frames of a transmission that are collected before the first of them is
/// played: 60 ms. This reserve bridges packets that come late.
const RX_PRIME_FRAMES: usize = 3;

/// The same for a transmission that is enhanced from its start. The
/// [`LiveWaveStream`] returns every frame three frames late, so the sound
/// begins one frame later than without enhancement.
const RX_PRIME_FRAMES_ENHANCED: usize = 1;

/// Frames of a file that the speaker gets at once: 60 ms. This reserve is for
/// devices that ask for more than a frame at a time.
const FILE_PRIME_FRAMES: usize = 3;

/// Samples of the blend between raw and enhanced audio: 10 ms.
const CROSSFADE_SAMPLES: usize = 80;

/// The way to the audio thread for the window and the session.
///
/// The session hands over received frames itself. The window would pass them on
/// only when it is drawn, every 50 ms, which is too late for some of them.
#[derive(Debug, Clone)]
pub(crate) struct AudioHandle {
    cmd_tx: std_mpsc::SyncSender<QueuedAudioCommand>,
    control: Arc<AudioControl>,
    status: AudioMailbox,
}

/// A command, and how many requests to stop there had been when it was given.
/// A start is dropped if a request to stop came after it.
#[derive(Debug)]
struct QueuedAudioCommand {
    generation: u64,
    recording_generation: u64,
    playback_generation: u64,
    command: AudioCommand,
}

/// What the audio thread can be asked to do.
#[derive(Debug)]
pub(crate) enum AudioCommand {
    /// Transmit the microphone.
    StartTx,
    /// End the transmission.
    StopTx,
    /// A station begins to transmit. Its frames get a decoder of their own.
    RxStart,
    /// Play a received frame.
    RxFrame(VoiceFrame),
    /// Fill in a frame that did not come. Without that there would be a pause
    /// of 20 ms.
    RxLost,
    /// The station has ended: play what is held back, and fade out.
    RxEnd,
    /// Play received audio enhanced (`true`) or as the decoder returns it.
    /// During a transmission the change is blended in.
    SetRxEnhance(bool),
    /// Send this text and this position with every transmission, from the next
    /// frame on.
    SetSlowData {
        /// The text, if there is one.
        text: Option<SlowDataTextMessage>,
        /// The position, if there is one.
        gps: Option<PositionReport>,
    },
    /// List the devices. The answer is an [`AudioStatus::DeviceList`].
    EnumerateDevices,
    /// Use other devices. This ends a transmission and a playback.
    SelectDevices {
        /// Name of the input device, or `None` for the default of the system.
        input: Option<String>,
        /// Name of the output device, or `None` for the default of the system.
        output: Option<String>,
    },
    /// Record received audio in a new WAV file.
    StartRecording {
        /// The directory of the recordings, which is created if it is missing.
        directory: std::path::PathBuf,
    },
    /// End the recording.
    StopRecording,
    /// Play a WAV file on this computer.
    PlayFile {
        /// The file.
        path: std::path::PathBuf,
    },
    /// End the playback. What the speaker buffer has, up to a second, is still
    /// played.
    StopPlayback,
    /// Transmit a WAV file.
    TransmitFile {
        /// The file.
        path: std::path::PathBuf,
    },
    /// Transmit two seconds of silence, which tests the link.
    TransmitSilence,
}

impl AudioCommand {
    /// Whether this begins a transmission.
    const fn is_transmission(&self) -> bool {
        matches!(
            self,
            Self::StartTx | Self::TransmitFile { .. } | Self::TransmitSilence
        )
    }

    /// Whether this belongs to a transmission of another station.
    const fn is_received(&self) -> bool {
        matches!(
            self,
            Self::RxStart | Self::RxFrame(_) | Self::RxLost | Self::RxEnd
        )
    }
}

/// How far a file or the silence is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    /// Time to its end.
    pub(crate) remaining: Duration,
    /// Its length.
    pub(crate) total: Duration,
}

/// What the audio thread tells the window.
#[derive(Debug)]
pub(crate) enum AudioStatus {
    /// The devices that there are.
    DeviceList {
        /// Names of the input devices.
        inputs: Vec<String>,
        /// Names of the output devices.
        outputs: Vec<String>,
    },
    /// The highest levels since the last report, from 0 to 1.
    Levels {
        /// Level of the audio that is sent.
        tx_peak: f32,
        /// Level of the received audio.
        rx_peak: f32,
    },
    /// Whether a recording is under way.
    Recording(bool),
    /// Whether a transmission is under way.
    Transmitting(bool),
    /// How far the playback of a file is, or `None` after its end.
    Playback(Option<Progress>),
    /// How far the transmission of a file or of the silence is, or `None` after
    /// its end and while the microphone is transmitted.
    TxProgress(Option<Progress>),
    /// Something failed.
    Error(AudioError),
}

/// Blends the beginning of `frame` with `prev`, the same moment from the other
/// source. The first sample is all `prev`; after [`CROSSFADE_SAMPLES`] samples
/// all is `frame`.
fn crossfade_frame(frame: &mut Frame, prev: &Frame) {
    #[expect(
        clippy::cast_precision_loss,
        reason = "CROSSFADE_SAMPLES is 80, exact in f32"
    )]
    let ramp_len = CROSSFADE_SAMPLES as f32;
    for i in 0..CROSSFADE_SAMPLES {
        #[expect(clippy::cast_precision_loss, reason = "i < 80, exact in f32")]
        let rising = 0.5 * (1.0 - (std::f32::consts::PI * i as f32 / ramp_len).cos());
        let (Some(slot), Some(&p)) = (frame.get_mut(i), prev.get(i)) else {
            continue;
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "convex blend of two i16 samples stays inside i16 range"
        )]
        {
            *slot = f32::from(p).mul_add(1.0 - rising, f32::from(*slot) * rising) as i16;
        }
    }
}

/// Enhancement of one RX stream. The tests of the router use a stand-in for
/// the [`LiveWaveStream`].
trait EnhanceStream {
    /// Takes the next frame and returns an earlier one, enhanced, once there is
    /// one.
    fn push(&mut self, frame: &Frame) -> Option<Frame>;
    /// Ends the stream and returns the frames that are still in it.
    fn finish(self) -> Vec<Frame>;
}

impl EnhanceStream for LiveWaveStream {
    fn push(&mut self, frame: &Frame) -> Option<Frame> {
        Self::push(self, frame)
    }

    fn finish(self) -> Vec<Frame> {
        Self::finish(self)
    }
}

/// Where a frame came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RxSource {
    /// From the decoder.
    Raw,
    /// From the enhancer.
    Enhanced,
}

/// The frames of a received transmission that were not played, raw and
/// enhanced. The operator can change between the two at any time.
///
/// A new frame joins the raw queue and goes through the enhancer, which returns
/// an earlier one for the enhanced queue. Both queues begin with the same
/// moment: whoever takes a frame from one drops its counterpart from the other,
/// so a change repeats and skips nothing. The first frame after a change is
/// blended with its counterpart ([`crossfade_frame`]).
///
/// The enhanced queue is shorter by the frames inside the enhancer, for which
/// [`RX_PRIME_FRAMES_ENHANCED`] allows.
struct RxTailRouter<S> {
    /// The raw queue.
    raw: VecDeque<Frame>,
    /// The enhanced queue.
    enhanced: VecDeque<Frame>,
    /// How many frames were played raw before the enhancer returned them. It
    /// is still to return their counterparts, which are dropped.
    enhanced_debt: usize,
    /// The enhancer of this transmission, while it is switched on.
    stream: Option<S>,
    /// Whether frames are taken from the enhanced queue. After
    /// [`Self::finish_stream`] this stays, so the end is played enhanced, too.
    enhance_selected: bool,
    /// Where the last frame came from.
    last_source: Option<RxSource>,
    /// The enhanced counterpart of the next raw frame, kept for the blend when
    /// the enhancer was switched off.
    xfade_prev: Option<Frame>,
    /// Whether one raw frame may stand in for an enhanced one that is not
    /// ready, right after the enhancer was switched on. After that frame the
    /// router waits, and the reserve in the speaker buffer bridges the wait.
    grace_available: bool,
    /// Whether a frame of this transmission was played. A transmission that is
    /// enhanced from its start needs no raw frame to stand in.
    served_any: bool,
}

impl<S: EnhanceStream> RxTailRouter<S> {
    /// Without a transmission: frames come out as they go in.
    const fn new() -> Self {
        Self {
            raw: VecDeque::new(),
            enhanced: VecDeque::new(),
            enhanced_debt: 0,
            stream: None,
            enhance_selected: false,
            last_source: None,
            xfade_prev: None,
            grace_available: false,
            served_any: false,
        }
    }

    /// Begin a transmission, with `stream` if it is to be enhanced.
    fn start_stream(&mut self, stream: Option<S>) {
        self.raw.clear();
        self.enhanced.clear();
        self.enhanced_debt = 0;
        self.enhance_selected = stream.is_some();
        self.stream = stream;
        self.last_source = None;
        self.xfade_prev = None;
        self.grace_available = false;
        self.served_any = false;
    }

    /// Add a frame of the decoder.
    fn push_frame(&mut self, frame: &Frame) {
        self.raw.push_back(*frame);
        let ready = self.stream.as_mut().and_then(|stream| stream.push(frame));
        self.enhanced.extend(ready);
        self.repay_debt();
    }

    /// Drop the enhanced frames that were played raw.
    fn repay_debt(&mut self) {
        while self.enhanced_debt > 0 && self.enhanced.pop_front().is_some() {
            self.enhanced_debt -= 1;
        }
    }

    /// Switch the enhancer on, also during a transmission. It gets every frame
    /// of the raw queue, so that both queues begin with the same moment.
    ///
    /// The change is immediate if the raw queue is longer than the delay of the
    /// enhancer. Otherwise it comes after one raw frame and a short wait.
    fn enhance_on(&mut self, mut stream: S) {
        self.enhanced.clear();
        self.enhanced_debt = 0;
        self.xfade_prev = None;
        let ready = self.raw.iter().filter_map(|frame| stream.push(frame));
        self.enhanced.extend(ready);
        self.stream = Some(stream);
        self.enhance_selected = true;
        self.grace_available = self.served_any;
    }

    /// Switch the enhancer off, also during a transmission. If the last frame
    /// was an enhanced one, the next one is kept for the blend.
    fn enhance_off(&mut self) {
        if self.last_source == Some(RxSource::Enhanced) {
            self.finish_stream();
            self.xfade_prev = self.enhanced.pop_front();
        }
        self.stream = None;
        self.enhance_selected = false;
        self.enhanced.clear();
        self.enhanced_debt = 0;
        self.grace_available = false;
    }

    /// Take the last frames out of the enhancer. Both queues then have every
    /// frame of the transmission that was not played.
    fn finish_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            self.enhanced.extend(stream.finish());
            self.repay_debt();
        }
    }

    /// Take the next frame to play, or `None` if it is not ready.
    fn next_frame(&mut self) -> Option<Frame> {
        let source = self.pick_source()?;
        let (mut frame, partner) = match source {
            RxSource::Enhanced => (self.enhanced.pop_front()?, self.raw.pop_front()),
            RxSource::Raw => {
                let frame = self.raw.pop_front()?;
                if self.stream.is_some() {
                    self.enhanced_debt += 1;
                }
                (frame, self.xfade_prev.take())
            }
        };
        if self.last_source.is_some_and(|last| last != source)
            && let Some(prev) = partner.as_ref()
        {
            crossfade_frame(&mut frame, prev);
        }
        self.last_source = Some(source);
        self.served_any = true;
        Some(frame)
    }

    /// Where the next frame comes from, or `None` to wait.
    fn pick_source(&mut self) -> Option<RxSource> {
        if self.enhance_selected {
            if !self.enhanced.is_empty() {
                return Some(RxSource::Enhanced);
            }
            if self.grace_available && !self.raw.is_empty() {
                self.grace_available = false;
                return Some(RxSource::Raw);
            }
            return None;
        }
        (!self.raw.is_empty()).then_some(RxSource::Raw)
    }
}

/// The slow data of a transmission: the operator's text and position, repeated
/// until it ends.
#[derive(Debug, Default)]
struct TxSlowData {
    /// Blocks of the text and the position. Empty sends filler.
    blocks: Vec<SlowDataBlock>,
    /// Index of the block that follows the one in progress.
    next_block: usize,
    /// Second half of the block in progress.
    second_half: Option<[u8; 3]>,
}

impl TxSlowData {
    /// Send this text and position from the next block on.
    ///
    /// # Errors
    ///
    /// Sends filler when `my_call` cannot be the source of a D-PRS sentence.
    fn set(
        &mut self,
        text: Option<SlowDataTextMessage>,
        gps: Option<&PositionReport>,
        my_call: &str,
    ) -> Result<(), DprsSourceError> {
        self.blocks.clear();
        self.next_block = 0;
        let mut blocks = Vec::new();
        if let Some(message) = text {
            blocks.extend(message.blocks());
        }
        if let Some(report) = gps {
            let source = DprsSource::from_dstar_callsign(my_call)?;
            blocks.extend(geo::dprs_line(source, report).blocks());
        }
        self.blocks = blocks;
        Ok(())
    }

    /// Slow data for the frame with this number.
    fn fragment(&mut self, sequence: FrameSequence) -> [u8; 3] {
        let second_half = self.second_half.take();
        let fragment = if sequence == FrameSequence::ZERO {
            None
        } else if sequence.get().is_multiple_of(2) {
            second_half
        } else {
            self.begin_block()
        };
        fragment.unwrap_or_else(|| slowdata::filler(sequence))
    }

    /// The first half of the next block, whose second half is kept.
    fn begin_block(&mut self) -> Option<[u8; 3]> {
        let [first, second] = self.blocks.get(self.next_block)?.fragments();
        self.next_block = (self.next_block + 1) % self.blocks.len();
        self.second_half = Some(second);
        Some(first)
    }
}

/// What the audio thread would get, in the tests of the window and the session.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct AudioRequests {
    commands: std_mpsc::Receiver<QueuedAudioCommand>,
    control: Arc<AudioControl>,
}

#[cfg(test)]
impl AudioRequests {
    /// The commands since the last call.
    pub(crate) fn commands(&self) -> Vec<AudioCommand> {
        self.commands
            .try_iter()
            .map(|queued| queued.command)
            .collect()
    }

    /// How often a transmission had to end.
    pub(crate) fn stops(&self) -> u64 {
        self.control.stop_generation.load(Ordering::Acquire)
    }
}

impl AudioHandle {
    /// A handle without an audio thread, its reports and what it is asked for.
    #[cfg(test)]
    pub(crate) fn test_handle() -> (Self, AudioMailbox, AudioRequests) {
        let (cmd_tx, commands) = std_mpsc::sync_channel(256);
        let status = AudioMailbox::default();
        let control = Arc::new(AudioControl::default());
        let handle = Self {
            cmd_tx,
            control: Arc::clone(&control),
            status: status.clone(),
        };
        (handle, status, AudioRequests { commands, control })
    }

    /// The station that may transmit.
    #[cfg(test)]
    pub(crate) fn identity(&self) -> Option<RoutingCallsign> {
        *self.control.identity()
    }

    /// Set the callsign that may transmit over the link, or `None` when there is
    /// no link, which ends a transmission.
    pub(crate) fn set_connected(&self, identity: Option<RoutingCallsign>) {
        *self.control.identity() = identity;
        if identity.is_none() {
            self.control.stop();
            self.status.send(AudioStatus::Transmitting(false));
        }
    }

    /// Start the audio thread. It opens no device before the first
    /// [`AudioCommand::SelectDevices`], and sends what the operator says to the
    /// session through `session_tx`. The thread itself calls `host`, which
    /// returns the computer with its devices. The caller has to end the thread
    /// with the returned [`AudioThread`].
    ///
    /// # Errors
    ///
    /// The system cannot start a thread. What fails later is reported with an
    /// [`AudioStatus::Error`].
    pub(crate) fn start(
        host: impl FnOnce() -> cpal::Host + Send + 'static,
        session_tx: tokio_mpsc::Sender<SessionCommand>,
    ) -> Result<(Self, AudioMailbox, AudioThread), std::io::Error> {
        let (cmd_tx, cmd_rx) = std_mpsc::sync_channel(256);
        let status = AudioMailbox::default();
        let status_tx = status.clone();
        let control = Arc::new(AudioControl::default());
        let worker_control = Arc::clone(&control);
        let worker = std::thread::Builder::new()
            .name("sextant-audio".into())
            .spawn(move || {
                run_audio_worker(host(), cmd_rx, session_tx, status_tx, worker_control);
            })?;
        Ok((
            Self {
                cmd_tx,
                control: Arc::clone(&control),
                status: status.clone(),
            },
            status,
            AudioThread { control, worker },
        ))
    }

    /// Give a command to the thread. If 256 commands wait or the thread has
    /// panicked, the window gets an [`AudioStatus::Error`]. The commands that
    /// stop something need no place among the 256. At the end of the program,
    /// which stops everything, commands are ignored.
    pub(crate) fn send(&self, cmd: AudioCommand) {
        if self.control.shutdown.load(Ordering::Acquire) {
            return;
        }
        if matches!(cmd, AudioCommand::StopTx) {
            self.control.stop();
            return;
        }
        if matches!(cmd, AudioCommand::StopRecording) {
            let _previous = self
                .control
                .recording_generation
                .fetch_add(1, Ordering::AcqRel);
            return;
        }
        if matches!(cmd, AudioCommand::StopPlayback) {
            let _previous = self
                .control
                .playback_generation
                .fetch_add(1, Ordering::AcqRel);
            return;
        }
        let queued = QueuedAudioCommand {
            generation: self.control.stop_generation.load(Ordering::Acquire),
            recording_generation: self.control.recording_generation.load(Ordering::Acquire),
            playback_generation: self.control.playback_generation.load(Ordering::Acquire),
            command: cmd,
        };
        if let Err(error) = self.cmd_tx.try_send(queued) {
            let error = match error {
                std_mpsc::TrySendError::Full(_) => AudioError::QueueFull,
                std_mpsc::TrySendError::Disconnected(_) => AudioError::WorkerStopped,
            };
            self.status.send(AudioStatus::Error(error));
        }
    }
}

fn run_audio_worker(
    host: cpal::Host,
    cmd_rx: std_mpsc::Receiver<QueuedAudioCommand>,
    session_tx: tokio_mpsc::Sender<SessionCommand>,
    status_tx: AudioMailbox,
    control: Arc<AudioControl>,
) {
    let mut worker = AudioWorker::new(host, cmd_rx, session_tx, status_tx, control);
    worker.refresh_device_list();
    worker.run();
    info!("audio worker shutting down");
}

/// What the audio thread works with.
struct AudioWorker {
    /// The computer with its devices.
    host: cpal::Host,
    /// The open devices.
    audio: AudioIo,
    encoder: AmbeEncoder,
    decoder: AmbeDecoder,
    /// The transmission that is under way. There is one at a time.
    tx: Option<TxSource>,
    mic_scratch: Vec<f32>,
    resampled_in: Vec<f32>,
    resampled_out: Vec<f32>,
    cmd_rx: std_mpsc::Receiver<QueuedAudioCommand>,
    session_tx: tokio_mpsc::Sender<SessionCommand>,
    status_tx: AudioMailbox,
    control: Arc<AudioControl>,
    /// The last requests to stop that were carried out.
    stop_generation: u64,
    recording_generation: u64,
    playback_generation: u64,
    /// The end of the last transmission, while the queue of the session has no
    /// room for it. No other transmission begins before it is sent.
    pending_end: Option<SessionCommand>,
    /// How loud the microphone was during this transmission.
    tx_stats: TxStats,
    /// Number of the next frame, which decides on its slow data. A transmission
    /// begins with frame 0.
    tx_superframe_idx: FrameSequence,
    /// The text and the position, ready to be sent.
    tx_slow_data: TxSlowData,
    tx_text: Option<SlowDataTextMessage>,
    tx_gps: Option<PositionReport>,
    /// Callsign of the last transmission, the source of the D-PRS sentence in
    /// `tx_slow_data`. Empty before the first one.
    tx_my_call: String,
    /// Highest levels since the last [`AudioStatus::Levels`], from 0 to 1.
    tx_peak: f32,
    rx_peak: f32,
    /// Turns of the loop since then.
    level_tick: u8,
    /// The recording that is under way.
    recorder: Option<Recording>,
    /// The file that is being played, at the rate of the output device.
    playback_file: Option<WavStream>,
    /// Lets a frame to the session every 20 ms.
    tx_pacer: FramePacer,
    /// Lets a frame of `playback_file` to the speaker every 20 ms.
    playback_pacer: FramePacer,
    /// Fades each received transmission in and out, and holds back a frame for
    /// that.
    rx_fade: StreamFade,
    /// Chooses between raw and enhanced audio before the fades.
    rx_router: RxTailRouter<LiveWaveStream>,
    /// The enhancer, whose weights are read when it is first needed.
    rx_enhancer: Option<LiveWaveEnhancer>,
    /// Whether the operator wants received audio enhanced.
    rx_enhance_enabled: bool,
    /// The resampled beginning of a transmission, until the reserve is
    /// complete.
    rx_prime: Vec<f32>,
    /// Frames in `rx_prime`.
    rx_prime_frames: usize,
    /// Frames that make the reserve complete: [`RX_PRIME_FRAMES`] or
    /// [`RX_PRIME_FRAMES_ENHANCED`].
    rx_prime_target: usize,
    /// Whether the reserve was played. Frames then go straight to the speaker.
    rx_primed: bool,
}

/// What a transmission sends.
enum TxSource {
    /// The microphone, until the operator ends it.
    Microphone,
    /// A file, to its end.
    File {
        /// The file at 8 kHz.
        samples: Box<WavStream>,
        /// Frames of zeros that were sent after it, for the delay of the
        /// encoder.
        tail_frames: u8,
    },
    /// This many frames of silence.
    Silence(u32),
}

impl TxSource {
    /// How far it is. The microphone has no end that is known.
    fn progress(&self) -> Option<Progress> {
        match self {
            Self::Microphone => None,
            Self::File { samples, .. } => Some(samples.progress()),
            Self::Silence(frames) => Some(Progress {
                remaining: FRAME_TIME * *frames,
                total: FRAME_TIME * SILENCE_FRAMES,
            }),
        }
    }
}

/// How loud the microphone was during a transmission.
#[derive(Debug, Default)]
struct TxStats {
    frames: u32,
    peak_max: f32,
    peak_sum: f64,
    /// Frames with a peak below 0.005, which is -46 dBFS.
    silent_frames: u32,
    /// Whether the level of the first frame was logged.
    logged_first: bool,
}

impl TxStats {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn record(&mut self, peak: f32) -> FirstFrameInfo {
        self.frames = self.frames.saturating_add(1);
        if peak > self.peak_max {
            self.peak_max = peak;
        }
        self.peak_sum += f64::from(peak);
        if peak < 0.005 {
            self.silent_frames = self.silent_frames.saturating_add(1);
        }
        if self.logged_first {
            FirstFrameInfo { peak: f32::NAN }
        } else {
            self.logged_first = true;
            FirstFrameInfo { peak }
        }
    }

    fn mean_peak(&self) -> f64 {
        if self.frames == 0 {
            0.0
        } else {
            self.peak_sum / f64::from(self.frames)
        }
    }
}

struct FirstFrameInfo {
    /// Peak of the first frame, or NaN for a later one.
    peak: f32,
}

/// Lets a frame pass every 20 ms.
///
/// The turns of the loop do not come at these times. A frame that goes out a
/// little late does not delay the ones after it. A delay of 20 ms or more is
/// not made up, so that no two frames go out at once.
#[derive(Debug)]
struct FramePacer {
    /// When the next frame is due.
    next: Instant,
}

impl FramePacer {
    const fn new(now: Instant) -> Self {
        Self { next: now }
    }

    fn take(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next += FRAME_TIME;
        if self.next <= now {
            self.next = now + FRAME_TIME;
        }
        true
    }
}

impl AudioWorker {
    /// Opens no device: the default ones may be missing where others are chosen.
    fn new(
        host: cpal::Host,
        cmd_rx: std_mpsc::Receiver<QueuedAudioCommand>,
        session_tx: tokio_mpsc::Sender<SessionCommand>,
        status_tx: AudioMailbox,
        control: Arc<AudioControl>,
    ) -> Self {
        Self {
            host,
            audio: AudioIo::default(),
            encoder: AmbeEncoder::new_with_lookahead(),
            decoder: AmbeDecoder::new(),
            tx: None,
            mic_scratch: Vec::with_capacity(65_536),
            resampled_in: Vec::with_capacity(AMBE_FRAME_SAMPLES),
            resampled_out: Vec::with_capacity(65_536),
            cmd_rx,
            session_tx,
            status_tx,
            control,
            stop_generation: 0,
            recording_generation: 0,
            playback_generation: 0,
            pending_end: None,
            tx_stats: TxStats::default(),
            tx_superframe_idx: FrameSequence::ZERO,
            tx_slow_data: TxSlowData::default(),
            tx_text: None,
            tx_gps: None,
            tx_my_call: String::new(),
            tx_peak: 0.0,
            rx_peak: 0.0,
            level_tick: 0,
            recorder: None,
            playback_file: None,
            tx_pacer: FramePacer::new(Instant::now()),
            playback_pacer: FramePacer::new(Instant::now()),
            rx_fade: StreamFade::new(),
            rx_router: RxTailRouter::new(),
            rx_enhancer: None,
            rx_enhance_enabled: false,
            rx_prime: Vec::with_capacity(65_536),
            rx_prime_frames: 0,
            rx_prime_target: RX_PRIME_FRAMES,
            rx_primed: false,
        }
    }

    fn run(&mut self) {
        loop {
            if self.control.shutdown.load(Ordering::Acquire) {
                break;
            }
            let generation = self.control.stop_generation.load(Ordering::Acquire);
            if generation != self.stop_generation {
                self.stop_generation = generation;
                self.end_transmission();
            }
            let recording_generation = self.control.recording_generation.load(Ordering::Acquire);
            if recording_generation != self.recording_generation {
                self.recording_generation = recording_generation;
                self.stop_recording();
            }
            let playback_generation = self.control.playback_generation.load(Ordering::Acquire);
            if playback_generation != self.playback_generation {
                self.playback_generation = playback_generation;
                self.stop_playback();
            }
            self.flush_end();
            let mut shutdown = false;
            for _ in 0..256 {
                match self.cmd_rx.try_recv() {
                    Ok(queued) => {
                        let stale_start = queued.command.is_transmission()
                            && queued.generation
                                != self.control.stop_generation.load(Ordering::Acquire);
                        let stale_recording =
                            matches!(queued.command, AudioCommand::StartRecording { .. })
                                && queued.recording_generation
                                    != self.control.recording_generation.load(Ordering::Acquire);
                        let stale_playback =
                            matches!(queued.command, AudioCommand::PlayFile { .. })
                                && queued.playback_generation
                                    != self.control.playback_generation.load(Ordering::Acquire);
                        if !stale_start && !stale_recording && !stale_playback {
                            self.handle_command(queued.command);
                        }
                    }
                    Err(std_mpsc::TryRecvError::Empty) => break,
                    Err(std_mpsc::TryRecvError::Disconnected) => {
                        shutdown = true;
                        break;
                    }
                }
            }
            if shutdown {
                break;
            }
            let now = Instant::now();
            self.pump_tx(now);
            self.pump_playback(now);
            if let Some(microphone) = self.audio.microphone.as_ref() {
                let lost = microphone.lost.swap(0, Ordering::AcqRel);
                if lost > 0 {
                    self.report_audio_error(AudioError::CaptureOverflow(lost));
                }
            }
            // The window is drawn every 50 ms, which is ten turns.
            self.level_tick += 1;
            if self.level_tick >= 10 {
                self.level_tick = 0;
                self.status_tx.send(AudioStatus::Levels {
                    tx_peak: self.tx_peak,
                    rx_peak: self.rx_peak,
                });
                self.tx_peak = 0.0;
                self.rx_peak = 0.0;
            }
            // Often enough for a frame every 20 ms.
            std::thread::sleep(Duration::from_millis(5));
        }
        self.end_transmission();
        self.stop_playback();
        self.record_last_frames();
        self.finish_rx_stream();
        self.stop_recording();
        self.control.shutdown.store(true, Ordering::Release);
    }

    /// Puts the received frames that still wait at the end into the recording,
    /// if one is under way. No other command that waits is carried out.
    fn record_last_frames(&mut self) {
        while self.recorder.is_some()
            && let Ok(queued) = self.cmd_rx.try_recv()
        {
            if queued.command.is_received() {
                self.handle_command(queued.command);
            }
        }
    }

    fn handle_command(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::StartTx => self.start_tx_capture(),
            AudioCommand::SetSlowData { text, gps } => {
                self.tx_text = text;
                self.tx_gps = gps;
                if !self.tx_my_call.is_empty()
                    && let Err(error) =
                        self.tx_slow_data
                            .set(self.tx_text, self.tx_gps.as_ref(), &self.tx_my_call)
                {
                    self.report_audio_error(AudioError::Gps(error));
                }
            }
            AudioCommand::EnumerateDevices => self.refresh_device_list(),
            AudioCommand::SelectDevices { input, output } => {
                self.select_devices(input.as_deref(), output.as_deref());
            }
            AudioCommand::StartRecording { directory } => self.start_recording(&directory),
            AudioCommand::StopRecording => self.stop_recording(),
            AudioCommand::PlayFile { path } => self.play_file(&path),
            AudioCommand::StopPlayback => self.stop_playback(),
            AudioCommand::TransmitFile { path } => self.transmit_file(&path),
            AudioCommand::TransmitSilence => self.transmit_silence(),
            AudioCommand::StopTx => self.end_transmission(),
            AudioCommand::RxStart => {
                tracing::info!("RX stream starting; decoder + playback reset");
                self.decoder = AmbeDecoder::new();
                self.rx_fade = StreamFade::new();
                self.rx_prime.clear();
                self.rx_prime_frames = 0;
                self.rx_primed = false;
                let stream = self.rx_enhance_enabled.then(|| self.begin_rx_enhancement());
                self.rx_prime_target = if stream.is_some() {
                    RX_PRIME_FRAMES_ENHANCED
                } else {
                    RX_PRIME_FRAMES
                };
                self.rx_router.start_stream(stream);
            }
            AudioCommand::RxEnd => self.finish_rx_stream(),
            AudioCommand::SetRxEnhance(enable) => self.set_rx_enhance(enable),
            AudioCommand::RxFrame(frame) => {
                tracing::trace!(
                    ambe = format_args!("{:02x?}", frame.ambe),
                    "RX frame received by audio worker"
                );
                let pcm_i16 = self.decoder.decode_frame(&frame.ambe);
                self.handle_rx_pcm(&pcm_i16);
            }
            AudioCommand::RxLost => {
                let pcm_i16 = self.decoder.conceal_frame();
                self.handle_rx_pcm(&pcm_i16);
            }
        }
    }

    /// Make the slow data of the next transmission, for the callsign of the
    /// link, which the header has as well. `false` without a link, while
    /// another transmission is under way, which goes on as it was, and if there
    /// is a position to send that cannot come from this callsign. All of them
    /// are reported.
    fn prepare_transmission(&mut self) -> bool {
        let identity = *self.control.identity();
        let result = match identity {
            None => Err(AudioError::NotConnected),
            Some(_) if self.pending_end.is_some() => Err(AudioError::TxEnding),
            Some(_) if self.tx.is_some() => Err(AudioError::AlreadyTransmitting),
            Some(identity) => {
                self.tx_my_call = identity.to_string();
                self.tx_slow_data
                    .set(self.tx_text, self.tx_gps.as_ref(), &self.tx_my_call)
                    .map_err(AudioError::Gps)
            }
        };
        if let Err(error) = result {
            self.report_audio_error(error);
            return false;
        }
        true
    }

    /// Opens a stream in the session and begins to send `source` to it. If the
    /// queue of the session is full, nothing begins, and that is reported.
    fn begin_transmission(&mut self, source: TxSource) {
        if self.session_tx.try_send(SessionCommand::StartTx).is_err() {
            self.report_audio_error(AudioError::SessionBusy);
            return;
        }
        self.tx_pacer = FramePacer::new(Instant::now());
        self.tx_superframe_idx = FrameSequence::ZERO;
        self.encoder = AmbeEncoder::new_with_lookahead();
        // First what is transmitted: with `Transmitting` alone the window would
        // take it for the voice.
        self.status_tx
            .send(AudioStatus::TxProgress(source.progress()));
        self.status_tx.send(AudioStatus::Transmitting(true));
        self.tx = Some(source);
        tracing::info!(callsign = %self.tx_my_call, "TX path enabled");
    }

    /// Begin to transmit the microphone, if one is open and
    /// [`Self::prepare_transmission`] finds nothing against it.
    fn start_tx_capture(&mut self) {
        if !self.prepare_transmission() {
            return;
        }
        let Some(microphone) = self.audio.microphone.as_mut() else {
            self.report_audio_error(AudioError::NoMicrophone);
            return;
        };
        microphone.drain();
        self.tx_stats.reset();
        self.begin_transmission(TxSource::Microphone);
    }

    /// Switch the enhancer on or off, also during a transmission.
    fn set_rx_enhance(&mut self, enable: bool) {
        if enable == self.rx_enhance_enabled {
            return;
        }
        self.rx_enhance_enabled = enable;
        if enable {
            let stream = self.begin_rx_enhancement();
            self.rx_router.enhance_on(stream);
        } else {
            self.rx_router.enhance_off();
        }
        tracing::info!(enabled = enable, "RX enhancement toggled");
        // The raw frames that waited for the enhancer are ready now.
        self.drain_rx_router();
    }

    /// Begin the enhancement of a stream.
    fn begin_rx_enhancement(&mut self) -> LiveWaveStream {
        self.rx_enhancer
            .get_or_insert_with(LiveWaveEnhancer::new)
            .stream()
    }

    /// Take a frame of the decoder, and play what is ready.
    fn handle_rx_pcm(&mut self, pcm_i16: &[i16; AMBE_FRAME_SAMPLES]) {
        self.rx_router.push_frame(pcm_i16);
        self.drain_rx_router();
    }

    /// Play every frame that is ready.
    fn drain_rx_router(&mut self) {
        while let Some(frame) = self.rx_router.next_frame() {
            if let Some(due) = self.rx_fade.push(frame) {
                self.emit_rx_frame(&due);
            }
        }
    }

    /// End a received transmission: play every frame that the enhancer, the
    /// fade and the reserve still hold. Raw or enhanced, it is as long as what
    /// was received.
    fn finish_rx_stream(&mut self) {
        self.rx_router.finish_stream();
        self.drain_rx_router();
        if let Some(last) = self.rx_fade.finish() {
            self.emit_rx_frame(&last);
        }
        self.flush_rx_prime();
        self.rx_prime_frames = 0;
        self.rx_primed = false;
        self.rx_router.start_stream(None);
        self.rx_prime_target = RX_PRIME_FRAMES;
    }

    /// Record a frame, measure its level, and play it.
    fn emit_rx_frame(&mut self, pcm_i16: &[i16; AMBE_FRAME_SAMPLES]) {
        if let Some(writer) = self.recorder.as_mut() {
            let mut failure = None;
            for &s in pcm_i16 {
                if let Err(error) = writer.writer.write_sample(s) {
                    failure = Some(error);
                    break;
                }
            }
            if let Some(error) = failure {
                self.report_audio_error(AudioError::Recording(error));
                self.stop_recording();
            }
        }
        self.resampled_in.clear();
        self.resampled_in
            .extend(pcm_i16.iter().copied().map(sample_to_f32));
        let rx_pk = self
            .resampled_in
            .iter()
            .fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        self.rx_peak = self.rx_peak.max(rx_pk);
        let Some(speaker) = self.audio.speaker.as_mut() else {
            return;
        };
        match speaker.resampler.process(&self.resampled_in) {
            Ok(samples) => self.resampled_out = samples,
            Err(error) => {
                self.report_audio_error(AudioError::Resample(error));
                return;
            }
        }
        if self.rx_primed {
            let lost = speaker.push(&self.resampled_out);
            self.report_speaker_loss(lost);
        } else {
            self.rx_prime.extend_from_slice(&self.resampled_out);
            self.rx_prime_frames = self.rx_prime_frames.saturating_add(1);
            if self.rx_prime_frames >= self.rx_prime_target {
                self.flush_rx_prime();
            }
        }
    }

    /// Play the reserve. The next frames go straight to the speaker.
    fn flush_rx_prime(&mut self) {
        if !self.rx_prime.is_empty()
            && let Some(speaker) = self.audio.speaker.as_mut()
        {
            let lost = speaker.push(&self.rx_prime);
            self.report_speaker_loss(lost);
        }
        self.rx_prime.clear();
        self.rx_primed = true;
    }

    fn refresh_device_list(&self) {
        match enumerate_devices(&self.host) {
            Ok(DeviceNames { inputs, outputs }) => self
                .status_tx
                .send(AudioStatus::DeviceList { inputs, outputs }),
            Err(error) => self.report_audio_error(AudioError::Device(error)),
        }
    }

    /// Close the devices and open others.
    fn select_devices(&mut self, input: Option<&str>, output: Option<&str>) {
        self.end_transmission();
        self.stop_playback();
        self.finish_rx_stream();
        // Some systems open a device only once.
        self.audio = AudioIo::default();
        self.audio = AudioIo::open(&self.host, input, output, &self.status_tx);
    }

    /// Begin a recording, unless one is under way.
    fn start_recording(&mut self, directory: &std::path::Path) {
        if self.recorder.is_some() {
            return;
        }
        match open_recording_writer(directory) {
            Ok(w) => {
                self.recorder = Some(w);
                self.status_tx.send(AudioStatus::Recording(true));
            }
            Err(e) => {
                self.report_audio_error(e);
            }
        }
    }

    /// End the recording: write the length into its header, and sync the file.
    fn stop_recording(&mut self) {
        if let Some(recording) = self.recorder.take() {
            if let Err(e) = recording.writer.finalize() {
                self.report_audio_error(AudioError::Recording(e));
            }
            if let Err(error) = recording.file.sync_all() {
                self.report_audio_error(AudioError::Io(error));
            }
            self.status_tx.send(AudioStatus::Recording(false));
        }
    }

    /// End the transmission, if one is under way.
    fn end_transmission(&mut self) {
        let Some(source) = self.tx.take() else {
            return;
        };
        if matches!(source, TxSource::Microphone) {
            self.log_microphone_level();
        }
        self.status_tx.send(AudioStatus::Transmitting(false));
        self.status_tx.send(AudioStatus::TxProgress(None));
        self.pending_end = Some(SessionCommand::EndTx);
        self.flush_end();
        tracing::info!("TX path disabled");
    }

    /// Log how loud the microphone was, and what to check if it was not.
    fn log_microphone_level(&self) {
        let stats = &self.tx_stats;
        let mean = stats.mean_peak();
        let silence_ratio = if stats.frames == 0 {
            0.0
        } else {
            f64::from(stats.silent_frames) / f64::from(stats.frames)
        };
        let diagnosis = if stats.peak_max < 0.001 {
            "silent, never above -60 dBFS: check the device, mute, gain and the permission of the \
             program to use it"
        } else if stats.peak_max < 0.02 {
            "very low, never above -34 dBFS: check the device, mute and gain"
        } else if silence_ratio > 0.7 {
            "below -46 dBFS in more than 70% of the frames: check the gain while you speak"
        } else {
            "loud enough"
        };
        tracing::info!(
            frames = stats.frames,
            peak_max = format_args!("{:.4}", stats.peak_max),
            peak_mean = format_args!("{mean:.4}"),
            silent_frames = stats.silent_frames,
            silence_ratio = format_args!("{:.1}%", silence_ratio * 100.0),
            "level of the microphone during the transmission: {diagnosis}"
        );
    }

    /// Send the end of the last transmission, if it was not sent yet. If the
    /// queue of the session is full, the next turn of the loop tries again.
    fn flush_end(&mut self) {
        let Some(command) = self.pending_end.take() else {
            return;
        };
        match self.session_tx.try_send(command) {
            // A session that has ended has sent the end itself.
            Ok(()) | Err(tokio_mpsc::error::TrySendError::Closed(_)) => {}
            Err(tokio_mpsc::error::TrySendError::Full(command)) => self.pending_end = Some(command),
        }
    }

    /// Play a WAV file on this computer. It takes the place of another one.
    fn play_file(&mut self, path: &std::path::Path) {
        let Some(speaker) = self.audio.speaker.as_ref() else {
            self.report_audio_error(AudioError::NoSpeaker);
            return;
        };
        match WavStream::open(path, speaker.rate) {
            Ok(file) => {
                self.status_tx
                    .send(AudioStatus::Playback(Some(file.progress())));
                self.playback_file = Some(file);
                self.playback_pacer = FramePacer::new(Instant::now());
                for _ in 0..FILE_PRIME_FRAMES {
                    self.play_file_frame();
                }
            }
            Err(error) => self.report_audio_error(AudioError::Wav(error)),
        }
    }

    fn stop_playback(&mut self) {
        self.playback_file = None;
        self.status_tx.send(AudioStatus::Playback(None));
    }

    /// Play the next 20 ms of a file, if it is time.
    fn pump_playback(&mut self, now: Instant) {
        if self.playback_pacer.take(now) {
            self.play_file_frame();
        }
    }

    /// Play the next 20 ms of a file, if the speaker buffer has room.
    fn play_file_frame(&mut self) {
        let (Some(speaker), Some(file)) =
            (self.audio.speaker.as_mut(), self.playback_file.as_mut())
        else {
            return;
        };
        let count = hw_samples_per_frame(speaker.rate);
        if speaker.samples.vacant_len() < count {
            return;
        }
        match file.next_samples(count) {
            Ok(samples) if samples.is_empty() => self.stop_playback(),
            Ok(samples) => {
                self.status_tx
                    .send(AudioStatus::Playback(Some(file.progress())));
                let lost = speaker.push(&samples);
                self.report_speaker_loss(lost);
            }
            Err(error) => {
                self.stop_playback();
                self.report_audio_error(AudioError::Wav(error));
            }
        }
    }

    /// Log a failure, and show it in the window.
    fn report_audio_error(&self, failure: AudioError) {
        error!(error = %failure, "audio operation failed");
        self.status_tx.send(AudioStatus::Error(failure));
    }

    fn report_speaker_loss(&self, samples: usize) {
        if samples > 0 {
            self.report_audio_error(AudioError::SpeakerOverflow(samples));
        }
    }

    /// Begin to transmit a WAV file, if [`Self::prepare_transmission`] finds
    /// nothing against it.
    fn transmit_file(&mut self, path: &std::path::Path) {
        if !self.prepare_transmission() {
            return;
        }
        match WavStream::open(path, AMBE_SAMPLE_RATE) {
            Ok(file) => self.begin_transmission(TxSource::File {
                samples: Box::new(file),
                tail_frames: 0,
            }),
            Err(error) => self.report_audio_error(AudioError::Wav(error)),
        }
    }

    /// Begin to transmit silence, if [`Self::prepare_transmission`] finds
    /// nothing against it.
    fn transmit_silence(&mut self) {
        if self.prepare_transmission() {
            self.begin_transmission(TxSource::Silence(SILENCE_FRAMES));
        }
    }

    /// The next frame of the transmission, or `None` if the microphone has not
    /// delivered it yet. At the end of a file or of the silence, and after a
    /// failure, the transmission ends and the result is `None`, too.
    fn next_tx_frame(&mut self) -> Option<[u8; 9]> {
        let samples = match self.tx.as_mut()? {
            TxSource::Microphone => self.next_mic_frame()?,
            TxSource::File { .. } => self.next_file_frame()?,
            TxSource::Silence(0) => {
                self.end_transmission();
                return None;
            }
            TxSource::Silence(frames) => {
                *frames -= 1;
                return Some(VoiceFrame::silence().ambe);
            }
        };
        self.encode(samples)
    }

    /// The next frame of the file that is transmitted; the last one may be
    /// shorter. Two frames of zeros follow, because the encoder returns its
    /// audio 40 ms late. Then the transmission ends and the result is `None`.
    fn next_file_frame(&mut self) -> Option<Vec<f32>> {
        let Some(TxSource::File {
            samples,
            tail_frames,
        }) = self.tx.as_mut()
        else {
            return None;
        };
        match samples.next_samples(AMBE_FRAME_SAMPLES) {
            Ok(chunk) if !chunk.is_empty() => return Some(chunk),
            Ok(_) if *tail_frames < 2 => {
                *tail_frames += 1;
                return Some(vec![0.0; AMBE_FRAME_SAMPLES]);
            }
            Ok(_) => {}
            Err(error) => self.report_audio_error(AudioError::Wav(error)),
        }
        self.end_transmission();
        None
    }

    /// The next 20 ms of the microphone at 8 kHz, or `None` if it has not
    /// delivered them yet.
    fn next_mic_frame(&mut self) -> Option<Vec<f32>> {
        let microphone = self.audio.microphone.as_mut()?;
        let count = hw_samples_per_frame(microphone.rate);
        self.mic_scratch.clear();
        if !microphone.pop(count, &mut self.mic_scratch) {
            return None;
        }
        let mic_peak = self
            .mic_scratch
            .iter()
            .fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        let first_frame = self.tx_stats.record(mic_peak);
        if !first_frame.peak.is_nan() {
            tracing::info!(
                first_peak = format_args!("{:.4}", first_frame.peak),
                "TX: first mic-chunk peak captured"
            );
        }
        match microphone.resampler.process(&self.mic_scratch) {
            Ok(samples) => Some(samples),
            Err(error) => {
                self.report_audio_error(AudioError::Resample(error));
                self.end_transmission();
                None
            }
        }
    }

    /// Encodes the samples of a frame. If that fails, the transmission ends.
    fn encode(&mut self, mut samples: Vec<f32>) -> Option<[u8; 9]> {
        // The last frame of a file is shorter, and the number of samples that a
        // resampler returns varies a little.
        samples.resize(AMBE_FRAME_SAMPLES, 0.0);
        let peak = samples.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        self.tx_peak = self.tx_peak.max(peak);
        match captured_pcm_frame(&samples) {
            Ok(frame) => Some(self.encoder.encode_frame(&frame)),
            Err(error) => {
                self.report_audio_error(AudioError::Pcm(error));
                self.end_transmission();
                None
            }
        }
    }

    /// Send the next frame of the transmission, if it is time.
    fn pump_tx(&mut self, now: Instant) {
        if self.tx.is_none() {
            // A transmission begins with what is said after its start.
            if let Some(microphone) = self.audio.microphone.as_mut() {
                microphone.drain();
            }
            return;
        }
        if !self.tx_pacer.take(now) {
            return;
        }
        let Some(ambe) = self.next_tx_frame() else {
            return;
        };
        let progress = self.tx.as_ref().and_then(TxSource::progress);
        self.status_tx.send(AudioStatus::TxProgress(progress));
        let slow_data = self.tx_slow_data.fragment(self.tx_superframe_idx);
        self.tx_superframe_idx = self.tx_superframe_idx.next();
        let frame = VoiceFrame { ambe, slow_data };
        if self
            .session_tx
            .try_send(SessionCommand::TxFrame(frame))
            .is_err()
        {
            self.report_audio_error(AudioError::SessionBusy);
            self.end_transmission();
        }
    }
}

/// The open devices. Each works without the other: without a speaker received
/// audio is dropped, and without a microphone only files can be sent.
#[derive(Default)]
struct AudioIo {
    microphone: Option<Microphone>,
    speaker: Option<Speaker>,
    /// The devices stay open as long as these are there.
    _streams: Vec<cpal::Stream>,
}

/// What an input device has recorded.
struct Microphone {
    /// A buffer of one second with one channel, to which the callback of the
    /// device mixes its channels.
    samples: ringbuf::HeapCons<f32>,
    rate: u32,
    /// From `rate` to 8 kHz.
    resampler: Resampler,
    /// Samples that found the buffer full.
    lost: Arc<std::sync::atomic::AtomicU64>,
}

/// What an output device has to play.
struct Speaker {
    /// A buffer of one second with one channel, which the callback of the
    /// device plays on all of its channels.
    samples: ringbuf::HeapProd<f32>,
    rate: u32,
    /// From 8 kHz to `rate`.
    resampler: Resampler,
}

/// Makes a frame for the encoder. The resampler can go a little beyond the
/// range of -1 to 1, which is cut off; infinity and NaN are errors.
fn captured_pcm_frame(samples: &[f32]) -> Result<PcmFrame, PcmError> {
    let mut frame: [f32; AMBE_FRAME_SAMPLES] =
        samples.try_into().map_err(|_| PcmError::Length {
            expected: AMBE_FRAME_SAMPLES,
            actual: samples.len(),
        })?;
    for (index, sample) in frame.iter_mut().enumerate() {
        if !sample.is_finite() {
            return Err(PcmError::NonFinite {
                index,
                value: *sample,
            });
        }
        *sample = sample.clamp(-1.0, 1.0);
    }
    PcmFrame::new(frame)
}

/// A recording that is under way.
struct Recording {
    writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    /// The same file, to sync it after the writer has closed.
    file: std::fs::File,
}

/// Creates the file of a recording in this directory: one channel, 8000 samples
/// per second, 16 bits. Its name has the time in Unix seconds, the process ID
/// and a number.
fn open_recording_writer(directory: &std::path::Path) -> Result<Recording, AudioError> {
    static NEXT_RECORDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    durable_file::create_directories(directory, Access::Standard)
        .map_err(|error| AudioError::Io(error.into()))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let ticket = NEXT_RECORDING.fetch_add(1, Ordering::Relaxed);
    let path = directory.join(format!("rx-{stamp}-{}-{ticket}.wav", std::process::id()));
    let file = durable_file::create_empty(path, Access::Standard)
        .map_err(|error| AudioError::Io(error.into()))?;
    let sync_file = file.try_clone().map_err(AudioError::Io)?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: AMBE_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)
        .map_err(AudioError::Recording)?;
    Ok(Recording {
        writer,
        file: sync_file,
    })
}

/// Names of the devices.
struct DeviceNames {
    inputs: Vec<String>,
    outputs: Vec<String>,
}

/// Lists the devices of the system.
fn enumerate_devices(host: &cpal::Host) -> Result<DeviceNames, DeviceError> {
    let names = |direction| -> Result<Vec<String>, DeviceError> {
        named_devices(host, direction)?
            .map(|device| device.map(|(name, _device)| name))
            .collect()
    };
    Ok(DeviceNames {
        inputs: names(Direction::Input)?,
        outputs: names(Direction::Output)?,
    })
}

/// The devices for one direction with their names.
fn named_devices(
    host: &cpal::Host,
    direction: Direction,
) -> Result<impl Iterator<Item = Result<(String, cpal::Device), DeviceError>>, DeviceError> {
    let devices = match direction {
        Direction::Input => host.input_devices(),
        Direction::Output => host.output_devices(),
    }
    .map_err(DeviceError::Enumerate)?;
    Ok(devices.map(|device| {
        let description = device.description().map_err(DeviceError::Name)?;
        Ok((description.name().to_owned(), device))
    }))
}

/// The device with this name, or the default one of the system without a name.
/// A device that is not there is an error; no other one takes its place.
fn pick_device(
    host: &cpal::Host,
    name: Option<&str>,
    direction: Direction,
) -> Result<cpal::Device, DeviceError> {
    if let Some(want) = name {
        for device in named_devices(host, direction)? {
            let (name, device) = device?;
            if name == want {
                return Ok(device);
            }
        }
        return Err(DeviceError::NamedMissing {
            direction,
            name: want.to_owned(),
        });
    }
    match direction {
        Direction::Input => host.default_input_device(),
        Direction::Output => host.default_output_device(),
    }
    .ok_or(DeviceError::Missing(direction))
}

/// The format to open a device with. It is the default one if its samples have
/// the type `f32`, `i16` or `u16`, or else the closest one that has such
/// samples. A format with other than 1 to 8 channels or 8000 to 192000 Hz is an
/// error.
fn stream_configuration(
    device: &cpal::Device,
    direction: Direction,
) -> Result<cpal::SupportedStreamConfig, DeviceError> {
    let default = match direction {
        Direction::Input => device.default_input_config(),
        Direction::Output => device.default_output_config(),
    }
    .map_err(DeviceError::Configuration)?;
    let selected = if audio_format_priority(default.sample_format()) == 0 {
        match direction {
            Direction::Input => select_supported_configuration(
                &default,
                device
                    .supported_input_configs()
                    .map_err(DeviceError::Configuration)?,
            ),
            Direction::Output => select_supported_configuration(
                &default,
                device
                    .supported_output_configs()
                    .map_err(DeviceError::Configuration)?,
            ),
        }
        .ok_or_else(|| DeviceError::Format(direction, default.sample_format()))?
    } else {
        default
    };
    let (channels, rate) = (selected.channels(), selected.sample_rate());
    if (1..=8).contains(&channels) && (8000..=192_000).contains(&rate) {
        Ok(selected)
    } else {
        Err(DeviceError::Geometry { channels, rate })
    }
}

/// The best of the formats that a device offers in place of `default`: `f32`
/// before `i16` and `u16`, then the same number of channels, then the closest
/// rate.
fn select_supported_configuration(
    default: &cpal::SupportedStreamConfig,
    alternatives: impl IntoIterator<Item = cpal::SupportedStreamConfigRange>,
) -> Option<cpal::SupportedStreamConfig> {
    alternatives
        .into_iter()
        .filter_map(|range| {
            if audio_format_priority(range.sample_format()) == 0
                || !(1..=8).contains(&range.channels())
            {
                return None;
            }
            let minimum = range.min_sample_rate().max(8_000);
            let maximum = range.max_sample_rate().min(192_000);
            if minimum > maximum {
                return None;
            }
            range.try_with_sample_rate(default.sample_rate().clamp(minimum, maximum))
        })
        .max_by_key(|configuration| {
            (
                audio_format_priority(configuration.sample_format()),
                configuration.channels() == default.channels(),
                Reverse(configuration.sample_rate().abs_diff(default.sample_rate())),
            )
        })
}

const fn audio_format_priority(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 3,
        SampleFormat::I16 => 2,
        SampleFormat::U16 => 1,
        _ => 0,
    }
}

impl AudioIo {
    /// Opens the devices with these names, or the default ones of the system.
    /// One that fails is `None`, and the other one works all the same.
    ///
    /// The window shows a failure, except that of the default microphone:
    /// listening needs none, and a transmission says that it is missing.
    fn open(
        host: &cpal::Host,
        input: Option<&str>,
        output: Option<&str>,
        status: &AudioMailbox,
    ) -> Self {
        let report = |error: DeviceError| {
            error!(%error, "an audio device is not open");
            status.send(AudioStatus::Error(AudioError::Device(error)));
        };
        // The speaker first: a headset can change its format when its
        // microphone starts.
        let speaker = open_speaker(host, output, status).map_err(report);
        let microphone = open_microphone(host, input, status).map_err(|error| {
            if input.is_some() {
                report(error);
            } else {
                tracing::warn!(%error, "the default microphone is not open; listening works");
            }
        });
        let (speaker, playing) = speaker.ok().unzip();
        let (microphone, recording) = microphone.ok().unzip();
        Self {
            microphone,
            speaker,
            _streams: playing.into_iter().chain(recording).collect(),
        }
    }
}

/// Opens the input device with this name, or the default one, and starts it.
fn open_microphone(
    host: &cpal::Host,
    name: Option<&str>,
    status: &AudioMailbox,
) -> Result<(Microphone, cpal::Stream), DeviceError> {
    let device = pick_device(host, name, Direction::Input)?;
    let configuration = stream_configuration(&device, Direction::Input)?;
    let (rate, channels) = (configuration.sample_rate(), configuration.channels());
    let (microphone, samples) = Microphone::new(rate)?;
    let lost = Arc::clone(&microphone.lost);
    let stream = build_input_stream(
        &device,
        &configuration,
        channels,
        samples,
        status.clone(),
        lost,
    )?;
    stream.play().map_err(DeviceError::Play)?;
    info!(rate, channels, "the microphone is open");
    Ok((microphone, stream))
}

/// Opens the output device with this name, or the default one, and starts it.
fn open_speaker(
    host: &cpal::Host,
    name: Option<&str>,
    status: &AudioMailbox,
) -> Result<(Speaker, cpal::Stream), DeviceError> {
    let device = pick_device(host, name, Direction::Output)?;
    let configuration = stream_configuration(&device, Direction::Output)?;
    let (rate, channels) = (configuration.sample_rate(), configuration.channels());
    let (speaker, samples) = Speaker::new(rate)?;
    let stream = build_output_stream(&device, &configuration, channels, samples, status.clone())?;
    stream.play().map_err(DeviceError::Play)?;
    info!(rate, channels, "the speaker is open");
    Ok((speaker, stream))
}

impl Microphone {
    /// A microphone with this rate, and the end of its buffer for the device.
    fn new(rate: u32) -> Result<(Self, ringbuf::HeapProd<f32>), DeviceError> {
        let (device, samples) = HeapRb::new(rate as usize).split();
        let resampler = Resampler::new(rate, AMBE_SAMPLE_RATE, hw_samples_per_frame(rate))
            .map_err(DeviceError::Resampler)?;
        let microphone = Self {
            samples,
            rate,
            resampler,
            lost: Arc::default(),
        };
        Ok((microphone, device))
    }

    /// Adds the next `count` samples to `out`. `false` if they are not there
    /// yet; `out` stays as it is then.
    fn pop(&mut self, count: usize, out: &mut Vec<f32>) -> bool {
        if self.samples.occupied_len() < count {
            return false;
        }
        out.extend(self.samples.pop_iter().take(count));
        true
    }

    /// Drops what was recorded up to now.
    fn drain(&mut self) {
        let _dropped = self.samples.clear();
    }
}

impl Speaker {
    /// A speaker with this rate, and the end of its buffer for the device.
    fn new(rate: u32) -> Result<(Self, ringbuf::HeapCons<f32>), DeviceError> {
        let (samples, device) = HeapRb::new(rate as usize).split();
        let resampler = Resampler::new(AMBE_SAMPLE_RATE, rate, AMBE_FRAME_SAMPLES)
            .map_err(DeviceError::Resampler)?;
        let speaker = Self {
            samples,
            rate,
            resampler,
        };
        Ok((speaker, device))
    }

    /// Plays samples. Returns how many of them found the buffer full.
    fn push(&mut self, samples: &[f32]) -> usize {
        push_speaker_samples(&mut self.samples, samples)
    }
}

/// Fills the buffer. Returns how many samples at the end did not fit.
fn push_speaker_samples(speaker: &mut ringbuf::HeapProd<f32>, samples: &[f32]) -> usize {
    for (index, &sample) in samples.iter().enumerate() {
        if speaker.try_push(sample).is_err() {
            return samples.len() - index;
        }
    }
    0
}

/// Converts one channel from one sample rate to another, in steps of the same
/// number of samples.
struct Resampler {
    inner: Async<f32>,
}

impl Resampler {
    /// From `in_rate` to `out_rate`, with `chunk` samples in each step.
    fn new(
        in_rate: u32,
        out_rate: u32,
        chunk: usize,
    ) -> Result<Self, rubato::ResamplerConstructionError> {
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: Some(0.95),
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let ratio = f64::from(out_rate) / f64::from(in_rate);
        let inner = Async::new_sinc(ratio, 1.0, &params, chunk, 1, FixedAsync::Input)?;
        Ok(Self { inner })
    }

    /// Converts one step.
    ///
    /// # Errors
    ///
    /// `input` does not have the number of samples that [`Self::new`] got.
    fn process(&mut self, input: &[f32]) -> Result<Vec<f32>, rubato::ResampleError> {
        let buffer = SequentialSlice::new(input, 1, input.len()).map_err(|_| {
            rubato::ResampleError::InsufficientInputBufferSize {
                expected: self.inner.input_frames_next(),
                actual: input.len(),
            }
        })?;
        let output = self.inner.process(&buffer, None)?;
        if output.channels() != 1 {
            return Err(rubato::ResampleError::WrongNumberOfOutputChannels {
                expected: 1,
                actual: output.channels(),
            });
        }
        Ok(output.take_data())
    }
}

/// Samples of 20 ms at this rate.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a fiftieth of a u32 is not negative and fits into a usize"
)]
fn hw_samples_per_frame(rate: u32) -> usize {
    (f64::from(rate) * 0.020).round() as usize
}

/// A sample as sound devices take and deliver it.
trait DeviceSample: cpal::SizedSample {
    /// The sample in unit scale.
    fn to_unit(self) -> f32;
    /// The sample for a value in unit scale.
    fn from_unit(value: f32) -> Self;
}

impl DeviceSample for f32 {
    fn to_unit(self) -> f32 {
        self
    }

    fn from_unit(value: f32) -> Self {
        value
    }
}

impl DeviceSample for i16 {
    fn to_unit(self) -> f32 {
        sample_to_f32(self)
    }

    fn from_unit(value: f32) -> Self {
        sample_to_i16(value)
    }
}

/// Unsigned samples have their zero at 32768: the sign bit is inverted.
impl DeviceSample for u16 {
    fn to_unit(self) -> f32 {
        sample_to_f32((self ^ 0x8000).cast_signed())
    }

    fn from_unit(value: f32) -> Self {
        sample_to_i16(value).cast_unsigned() ^ 0x8000
    }
}

fn build_input_stream(
    device: &cpal::Device,
    cfg: &cpal::SupportedStreamConfig,
    channels: u16,
    mic_prod: ringbuf::HeapProd<f32>,
    status: AudioMailbox,
    capture_lost: Arc<std::sync::atomic::AtomicU64>,
) -> Result<cpal::Stream, DeviceError> {
    let build = match cfg.sample_format() {
        SampleFormat::F32 => input_stream::<f32>,
        SampleFormat::I16 => input_stream::<i16>,
        SampleFormat::U16 => input_stream::<u16>,
        other => return Err(DeviceError::Format(Direction::Input, other)),
    };
    build(
        device,
        cfg.config(),
        channels,
        mic_prod,
        status,
        capture_lost,
    )
}

fn input_stream<S: DeviceSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: u16,
    mut mic_prod: ringbuf::HeapProd<f32>,
    status: AudioMailbox,
    capture_lost: Arc<std::sync::atomic::AtomicU64>,
) -> Result<cpal::Stream, DeviceError> {
    device
        .build_input_stream(
            config,
            move |data: &[S], _: &cpal::InputCallbackInfo| {
                write_mono(data, channels, &mut mic_prod, &capture_lost);
            },
            move |error| status.send(AudioStatus::Error(AudioError::Stream(error))),
            None,
        )
        .map_err(DeviceError::Build)
}

fn build_output_stream(
    device: &cpal::Device,
    cfg: &cpal::SupportedStreamConfig,
    channels: u16,
    speaker_cons: ringbuf::HeapCons<f32>,
    status: AudioMailbox,
) -> Result<cpal::Stream, DeviceError> {
    let build = match cfg.sample_format() {
        SampleFormat::F32 => output_stream::<f32>,
        SampleFormat::I16 => output_stream::<i16>,
        SampleFormat::U16 => output_stream::<u16>,
        other => return Err(DeviceError::Format(Direction::Output, other)),
    };
    build(device, cfg.config(), channels, speaker_cons, status)
}

fn output_stream<S: DeviceSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: u16,
    mut speaker_cons: ringbuf::HeapCons<f32>,
    status: AudioMailbox,
) -> Result<cpal::Stream, DeviceError> {
    device
        .build_output_stream(
            config,
            move |data: &mut [S], _: &cpal::OutputCallbackInfo| {
                fill_from_mono(data, channels, &mut speaker_cons);
            },
            move |error| status.send(AudioStatus::Error(AudioError::Stream(error))),
            None,
        )
        .map_err(DeviceError::Build)
}

/// Queues the mean of the channels of each captured frame; `lost` counts the
/// frames that found the queue full.
fn write_mono<S: DeviceSample>(
    data: &[S],
    channels: u16,
    mic_prod: &mut ringbuf::HeapProd<f32>,
    lost: &std::sync::atomic::AtomicU64,
) {
    for frame in data.chunks(usize::from(channels)) {
        let sum: f32 = frame.iter().copied().map(S::to_unit).sum();
        #[expect(
            clippy::cast_precision_loss,
            reason = "a frame has at most eight samples, which f32 represents exactly"
        )]
        let mean = sum / frame.len() as f32;
        if mic_prod.try_push(mean).is_err() {
            let _previous = lost.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Plays one queued sample on all channels of each frame, and silence when the
/// queue is empty.
fn fill_from_mono<S: DeviceSample>(
    data: &mut [S],
    channels: u16,
    speaker_cons: &mut ringbuf::HeapCons<f32>,
) {
    for frame in data.chunks_mut(usize::from(channels)) {
        frame.fill(S::from_unit(speaker_cons.try_pop().unwrap_or(0.0)));
    }
}

#[cfg(test)]
mod tests {
    use super::computer::{Device, computer};
    use super::{
        AudioCommand, AudioError, AudioHandle, AudioIo, AudioMailbox, AudioStatus, AudioWorker,
        DeviceError, Direction, DprsSource, FramePacer, FrameSequence, Microphone, Resampler,
        SampleFormat, SessionCommand, SlowDataTextMessage, Speaker, TxSlowData, TxSource,
        VoiceFrame, captured_pcm_frame, geo, run_audio_worker, select_supported_configuration,
        slowdata,
    };
    use dstar_gateway_core::slowdata::{SlowData, SlowDataCollector};
    use mbelib_rs::sample_to_f32;
    use ringbuf::traits::{Observer as _, Producer as _};
    use std::time::{Duration, Instant};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Format of the files that need no resampling.
    const WAV: hound::WavSpec = hound::WavSpec {
        channels: 1,
        sample_rate: 8000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };

    /// Milliseconds from one turn of the audio thread to the next one. It
    /// sleeps for 5 ms, and the system wakes it a little later.
    const TURN: u64 = 6;

    /// A file with one second of a constant level.
    fn one_second(directory: &tempfile::TempDir) -> Result<std::path::PathBuf, hound::Error> {
        let path = directory.path().join("second.wav");
        let mut file = hound::WavWriter::create(&path, WAV)?;
        for _ in 0..8_000 {
            file.write_sample(8192_i16)?;
        }
        file.finalize()?;
        Ok(path)
    }

    #[test]
    fn the_microphone_is_sent_as_fast_as_it_records() -> TestResult {
        let (mut worker, _unused, _status) = worker();
        let (sender, mut session) = tokio::sync::mpsc::channel(128);
        worker.session_tx = sender;
        let (microphone, mut device) = Microphone::new(8_000)?;
        worker.audio.microphone = Some(microphone);
        *worker.control.identity() = Some("W1AW".parse()?);
        worker.handle_command(AudioCommand::StartTx);
        let start = Instant::now();
        for millisecond in 1..=2_000 {
            let _recorded = device.push_slice(&[0.25; 8]);
            if millisecond % TURN == 0 {
                worker.pump_tx(start + Duration::from_millis(millisecond));
            }
        }
        let mut frames = 0;
        while let Ok(command) = session.try_recv() {
            frames += u32::from(matches!(command, SessionCommand::TxFrame(_)));
        }
        assert!(frames >= 98, "{frames} frames of 20 ms in two seconds");
        let microphone = worker.audio.microphone.as_ref().ok_or("no microphone")?;
        let waiting = microphone.samples.occupied_len();
        assert!(waiting < 2 * 160, "{waiting} samples are not sent yet");
        Ok(())
    }

    #[test]
    fn a_file_is_sent_in_the_time_that_it_lasts() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (mut worker, _unused, _status) = worker();
        let (sender, _session) = tokio::sync::mpsc::channel(128);
        worker.session_tx = sender;
        *worker.control.identity() = Some("W1AW".parse()?);
        worker.transmit_file(&one_second(&directory)?);
        let start = Instant::now();
        let end = (0..5_000)
            .step_by(6)
            .find(|millisecond| {
                worker.pump_tx(start + Duration::from_millis(*millisecond));
                worker.tx.is_none()
            })
            .ok_or("the transmission does not end")?;
        // One second, and 40 ms for the delay of the encoder.
        assert!((1_040..1_060).contains(&end), "it ended after {end} ms");
        Ok(())
    }

    #[test]
    fn the_silence_lasts_two_seconds_and_nothing_else_is_sent_meanwhile() -> TestResult {
        let (mut worker, _unused, status) = worker();
        let (sender, mut session) = tokio::sync::mpsc::channel(128);
        worker.session_tx = sender;
        *worker.control.identity() = Some("W1AW".parse()?);
        let text: SlowDataTextMessage = "good evening".parse()?;
        worker.tx_text = Some(text);
        worker.handle_command(AudioCommand::TransmitSilence);
        let start = Instant::now();
        let mut remaining = Vec::new();
        let mut milliseconds = 0;
        while worker.tx.is_some() && milliseconds < 5_000 {
            for report in status.drain() {
                if let AudioStatus::TxProgress(Some(progress)) = report {
                    remaining.push(progress.remaining);
                }
            }
            for other in [
                AudioCommand::StartTx,
                AudioCommand::TransmitFile {
                    path: "unused.wav".into(),
                },
                AudioCommand::TransmitSilence,
            ] {
                worker.handle_command(other);
                let reports = status.drain();
                assert!(
                    matches!(
                        reports.as_slice(),
                        [AudioStatus::Error(AudioError::AlreadyTransmitting)]
                    ),
                    "after {milliseconds} ms: {reports:?}"
                );
            }
            worker.pump_tx(start + Duration::from_millis(milliseconds));
            milliseconds += TURN;
        }
        assert!(
            (2_000..2_020).contains(&milliseconds),
            "it ended after {milliseconds} ms"
        );
        let steps = (0..=100).rev().map(|frames| super::FRAME_TIME * frames);
        assert_eq!(remaining, Vec::from_iter(steps), "what the window shows");

        assert!(
            matches!(session.try_recv()?, SessionCommand::StartTx),
            "the start"
        );
        let mut receiver = SlowDataCollector::new();
        let mut sequence = FrameSequence::ZERO;
        let mut texts = 0;
        for number in 0..100 {
            let command = session.try_recv()?;
            let SessionCommand::TxFrame(frame) = command else {
                return Err(format!("frame {number}: {command:?}").into());
            };
            assert_eq!(frame.ambe, VoiceFrame::silence().ambe, "frame {number}");
            for received in receiver.push(sequence, frame.slow_data) {
                assert_eq!(received?, SlowData::Text(text), "frame {number}");
                texts += 1;
            }
            sequence = sequence.next();
        }
        // 95 of the frames have slow data. That is 47 blocks, four for a text.
        assert_eq!(texts, 11, "the text goes on while others are refused");
        assert!(
            matches!(session.try_recv()?, SessionCommand::EndTx),
            "the end"
        );
        assert!(session.try_recv().is_err(), "one transmission");
        Ok(())
    }

    #[test]
    fn what_was_stopped_while_it_waited_does_not_begin() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = one_second(&directory)?;
        let recordings = directory.path().join("recordings");
        let start_and_stop = |case| match case {
            "voice" => [AudioCommand::StartTx, AudioCommand::StopTx],
            "file" => [
                AudioCommand::TransmitFile { path: path.clone() },
                AudioCommand::StopTx,
            ],
            "silence" => [AudioCommand::TransmitSilence, AudioCommand::StopTx],
            "playback" => [
                AudioCommand::PlayFile { path: path.clone() },
                AudioCommand::StopPlayback,
            ],
            _ => [
                AudioCommand::StartRecording {
                    directory: recordings.clone(),
                },
                AudioCommand::StopRecording,
            ],
        };
        // Whether a thread that finds both requests at once begins something.
        let begins = |requests: [AudioCommand; 2]| -> Result<bool, Box<dyn std::error::Error>> {
            let (handle, status, queue) = AudioHandle::test_handle();
            handle.set_connected(Some("W1AW".parse()?));
            for request in requests {
                handle.send(request);
            }
            // Without a handle the thread ends after its last command.
            drop(handle);
            let (sender, mut session) = tokio::sync::mpsc::channel(8);
            let computer = computer(&[Device::Microphone, Device::Speaker]);
            let mut worker =
                AudioWorker::new(computer, queue.commands, sender, status, queue.control);
            worker.select_devices(None, None);
            worker.run();
            let speaker = worker.audio.speaker.as_ref().ok_or("no speaker")?;
            Ok(session.try_recv().is_ok()
                || speaker.samples.occupied_len() > 0
                || recordings.exists())
        };
        // The recording comes last, because its directory stays.
        for case in ["voice", "file", "silence", "playback", "recording"] {
            let [start, stop] = start_and_stop(case);
            assert!(!begins([start, stop])?, "{case}: stopped");
            let [start, stop] = start_and_stop(case);
            assert!(begins([stop, start])?, "{case}: started again");
        }
        Ok(())
    }

    #[test]
    fn a_file_is_played_without_a_gap() -> TestResult {
        let directory = tempfile::tempdir()?;
        let file = one_second(&directory)?;
        // Milliseconds that the device asks for at a time.
        for block in [10, 50] {
            let (mut worker, _session, _status) = worker();
            let (speaker, mut device) = Speaker::new(8_000)?;
            worker.audio.speaker = Some(speaker);
            worker.play_file(&file);
            let start = Instant::now();
            let mut played = Vec::new();
            for millisecond in 0..1_200 {
                if millisecond % TURN == 0 {
                    worker.pump_playback(start + Duration::from_millis(millisecond));
                }
                if millisecond % block == 5 {
                    let mut samples = vec![0.0_f32; usize::try_from(block * 8)?];
                    super::fill_from_mono(&mut samples, 1, &mut device);
                    played.append(&mut samples);
                }
            }
            let heard = played.iter().take_while(|sample| **sample > 0.0).count();
            assert_eq!(
                heard, 8_000,
                "samples until a silence, {block} ms at a time"
            );
        }
        Ok(())
    }

    #[test]
    fn a_file_starts_one_transmission_at_a_time() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("voice.wav");
        let mut file = hound::WavWriter::create(&path, WAV)?;
        for _ in 0..800 {
            file.write_sample(8192_i16)?;
        }
        file.finalize()?;
        let (mut worker, mut session, status) = worker();
        *worker.control.identity() = Some("W1AW".parse()?);
        let refusal = || {
            let last = status.drain().pop();
            match last {
                Some(AudioStatus::Error(error)) => Ok(error),
                other => Err(format!("no refusal: {other:?}")),
            }
        };

        worker.transmit_file(&directory.path().join("missing.wav"));
        assert!(matches!(refusal()?, AudioError::Wav(_)), "missing file");
        assert!(session.try_recv().is_err(), "a missing file is not sent");

        worker.transmit_file(&path);
        let reports = status.drain();
        assert!(
            matches!(
                reports.as_slice(),
                [
                    AudioStatus::TxProgress(Some(_)),
                    AudioStatus::Transmitting(true)
                ]
            ),
            "{reports:?}"
        );
        worker.transmit_file(&path);
        assert!(
            matches!(refusal()?, AudioError::AlreadyTransmitting),
            "second file"
        );
        worker.end_transmission();
        let _stopped = status.drain();
        worker.transmit_file(&path);
        assert!(
            matches!(refusal()?, AudioError::TxEnding),
            "the end of the first file still waits for room in the session"
        );
        assert!(
            matches!(session.try_recv()?, SessionCommand::StartTx),
            "the session got one start"
        );
        assert!(session.try_recv().is_err(), "the session got nothing else");

        worker.flush_end();
        worker.transmit_file(&path);
        assert!(
            matches!(refusal()?, AudioError::SessionBusy),
            "the session has no room for another start"
        );
        assert!(worker.tx.is_none(), "a refused file is not sent");
        Ok(())
    }

    #[test]
    fn a_file_is_sent_to_its_last_sample() -> TestResult {
        static NEXT_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ticket = NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sextant-file-tail-{}-{ticket}.wav",
            std::process::id()
        ));
        let mut writer = hound::WavWriter::create(&path, WAV)?;
        for _ in 0..160 {
            writer.write_sample(8192_i16)?;
        }
        writer.finalize()?;
        let (mut worker, _unused, _status) = worker();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(8);
        worker.session_tx = sender;
        worker.tx = Some(TxSource::File {
            samples: Box::new(super::WavStream::open(&path, 8000)?),
            tail_frames: 0,
        });
        let start = Instant::now();
        worker.tx_pacer = FramePacer::new(start);
        let mut frames = Vec::new();
        let mut ended = false;
        for tick in 0..5 {
            worker.pump_tx(start + Duration::from_millis(tick * 20));
            while let Ok(command) = receiver.try_recv() {
                match command {
                    SessionCommand::TxFrame(frame) => {
                        assert!(!ended, "voice after the end of the stream");
                        frames.push(frame.ambe);
                    }
                    SessionCommand::EndTx => ended = true,
                    _ => return Err("unexpected file-transmit command".into()),
                }
            }
        }
        let mut reference = mbelib_rs::AmbeEncoder::new_with_lookahead();
        let input = mbelib_rs::PcmFrame::from([8192_i16; 160]);
        let silence = mbelib_rs::PcmFrame::from([0_i16; 160]);
        let expected = [
            reference.encode_frame(&input),
            reference.encode_frame(&silence),
            reference.encode_frame(&silence),
        ];
        assert_eq!(frames, expected, "the file, and the delay of the encoder");
        assert!(ended, "end of the stream");
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn device_samples_have_one_scale_in_every_format() {
        for sample in i16::MIN..=i16::MAX {
            let unsigned = u16::from_ne_bytes(sample.wrapping_add(i16::MIN).to_ne_bytes());
            let value = super::DeviceSample::to_unit(sample);
            assert!(
                (super::DeviceSample::to_unit(unsigned) - value).abs() == 0.0,
                "{unsigned} and {sample} are the same level"
            );
            let played: i16 = super::DeviceSample::from_unit(value);
            assert_eq!(played, sample.max(-i16::MAX), "{sample} is played as it is");
            let played: u16 = super::DeviceSample::from_unit(value);
            assert_eq!(played, unsigned.max(1), "{unsigned} is played as it is");
        }
    }

    #[test]
    fn an_empty_queue_plays_silence_on_all_channels() -> TestResult {
        use ringbuf::traits::{Producer as _, Split as _};

        let (mut speaker, mut output) = ringbuf::HeapRb::<f32>::new(1).split();
        speaker.try_push(-0.5).map_err(|_| "the queue is full")?;
        let mut played = [0_u16; 4];
        super::fill_from_mono(&mut played, 2, &mut output);
        assert_eq!(
            played,
            [0x4000, 0x4000, 0x8000, 0x8000],
            "one sample, then silence"
        );
        Ok(())
    }

    #[test]
    fn samples_that_find_a_buffer_full_are_counted() -> TestResult {
        use ringbuf::traits::{Consumer as _, Split as _};

        let (mut microphone, mut input) = ringbuf::HeapRb::<f32>::new(1).split();
        let lost = std::sync::atomic::AtomicU64::new(0);
        super::write_mono(
            &[0.25, 0.75, 1.0, -1.0, 0.5, 0.5],
            2,
            &mut microphone,
            &lost,
        );
        assert_eq!(
            lost.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "lost samples of the microphone"
        );
        let sample = input.try_pop().ok_or("the first sample is missing")?;
        assert!(
            (sample - 0.5).abs() < f32::EPSILON,
            "mean of both channels: {sample}"
        );
        let (mut speaker, mut output) = ringbuf::HeapRb::<f32>::new(1).split();
        assert_eq!(
            super::push_speaker_samples(&mut speaker, &[0.25, 0.5, 0.75]),
            2,
            "lost samples of the speaker"
        );
        assert!(output.try_pop().is_some(), "the first sample is played");
        Ok(())
    }

    #[test]
    fn a_transmission_has_the_callsign_of_the_link() -> TestResult {
        let (mut worker, _session, _status) = worker();
        *worker.control.identity() = Some("W1AW".parse()?);
        worker.tx_my_call = "OTHER".to_owned();
        worker.tx_gps = geo::position_report(40.5, -60.25, '>', "test");
        assert!(worker.prepare_transmission(), "with a link");
        assert_eq!(worker.tx_my_call, "W1AW", "callsign");
        assert!(!worker.tx_slow_data.blocks.is_empty(), "the position");
        *worker.control.identity() = None;
        assert!(!worker.prepare_transmission(), "without a link");
        Ok(())
    }

    #[test]
    fn a_computer_without_a_microphone_plays_what_it_receives() -> TestResult {
        for devices in [
            &[Device::Speaker][..],
            &[Device::BrokenMicrophone, Device::Speaker],
        ] {
            let (mut worker, mut session, status) = worker();
            worker.audio = AudioIo::open(&computer(devices), None, None, &status);
            let reports = status.drain();
            assert!(reports.is_empty(), "listening works: {reports:?}");

            worker.handle_command(AudioCommand::RxStart);
            for _ in 0..10 {
                worker.handle_command(AudioCommand::RxFrame(VoiceFrame::silence()));
            }
            worker.handle_command(AudioCommand::RxEnd);
            let speaker = worker.audio.speaker.as_ref().ok_or("no speaker")?;
            let waiting = speaker.samples.occupied_len();
            assert!(waiting > 9 * 960, "{waiting} samples wait for the device");

            *worker.control.identity() = Some("W1AW".parse()?);
            worker.handle_command(AudioCommand::StartTx);
            let reports = status.drain();
            assert!(
                matches!(
                    reports.as_slice(),
                    [AudioStatus::Error(AudioError::NoMicrophone)]
                ),
                "a transmission says what is missing: {reports:?}"
            );
            assert!(session.try_recv().is_err(), "nothing is sent");
        }
        Ok(())
    }

    #[test]
    fn a_computer_without_a_speaker_sends_the_microphone() -> TestResult {
        let (mut worker, _unused, status) = worker();
        let (sender, mut session) = tokio::sync::mpsc::channel(8);
        worker.session_tx = sender;
        worker.audio = AudioIo::open(&computer(&[Device::Microphone]), None, None, &status);
        assert!(worker.audio.microphone.is_some(), "it is open");
        let reports = status.drain();
        assert!(
            matches!(
                reports.as_slice(),
                [AudioStatus::Error(AudioError::Device(
                    DeviceError::Missing(Direction::Output)
                ))]
            ),
            "nothing can be heard: {reports:?}"
        );
        worker.handle_command(AudioCommand::PlayFile {
            path: "unused.wav".into(),
        });
        let reports = status.drain();
        assert!(
            matches!(
                reports.as_slice(),
                [AudioStatus::Error(AudioError::NoSpeaker)]
            ),
            "a file is not played: {reports:?}"
        );

        // A microphone whose samples the test delivers.
        let (microphone, mut device) = Microphone::new(48_000)?;
        worker.audio.microphone = Some(microphone);
        *worker.control.identity() = Some("W1AW".parse()?);
        let _before = device.push_slice(&[0.5; 1920]);
        worker.handle_command(AudioCommand::StartTx);
        let start = Instant::now();
        worker.pump_tx(start);
        let _after = device.push_slice(&[0.5; 960]);
        worker.pump_tx(start + Duration::from_millis(20));
        worker.pump_tx(start + Duration::from_millis(40));
        assert!(
            matches!(session.try_recv()?, SessionCommand::StartTx),
            "the start"
        );
        assert!(
            matches!(session.try_recv()?, SessionCommand::TxFrame(_)),
            "what was said after the start"
        );
        assert!(session.try_recv().is_err(), "and nothing from before it");
        Ok(())
    }

    #[test]
    fn a_selected_device_that_does_not_open_leaves_the_other_one_alone() {
        let both = [
            Device::BrokenMicrophone,
            Device::Microphone,
            Device::Speaker,
        ];
        for (input, output, open) in [
            (Some("Microphone"), Some("Speaker"), (true, true)),
            (Some("BrokenMicrophone"), Some("Speaker"), (false, true)),
            (Some("Headset"), None, (false, true)),
            (Some("Microphone"), Some("Headset"), (true, false)),
        ] {
            let status = AudioMailbox::default();
            let audio = AudioIo::open(&computer(&both), input, output, &status);
            assert_eq!(
                (audio.microphone.is_some(), audio.speaker.is_some()),
                open,
                "{input:?} and {output:?}"
            );
            let reports = status.drain();
            assert_eq!(
                reports.len(),
                usize::from(open != (true, true)),
                "{input:?} and {output:?}: {reports:?}"
            );
        }
    }

    #[test]
    fn a_default_speaker_that_is_not_chosen_is_not_missed() {
        let devices = [
            Device::BrokenSpeaker,
            Device::Speaker,
            Device::BrokenMicrophone,
            Device::Microphone,
        ];
        for (output, errors) in [(Some("Speaker"), 0), (None, 1)] {
            let (handle, status, requests) = AudioHandle::test_handle();
            let (session, _receiver) = tokio::sync::mpsc::channel(1);
            handle.send(AudioCommand::SelectDevices {
                input: Some("Microphone".to_owned()),
                output: output.map(str::to_owned),
            });
            // Without a handle the thread ends after its last command.
            drop(handle);
            run_audio_worker(
                computer(&devices),
                requests.commands,
                session,
                status.clone(),
                requests.control,
            );
            let reports = status.drain();
            let failures = reports
                .iter()
                .filter(|report| matches!(report, AudioStatus::Error(_)))
                .count();
            assert_eq!(failures, errors, "speaker {output:?}: {reports:?}");
        }
    }

    fn worker() -> (
        AudioWorker,
        tokio::sync::mpsc::Receiver<SessionCommand>,
        AudioMailbox,
    ) {
        let (_commands, receiver) = std::sync::mpsc::sync_channel(1);
        let (session, session_receiver) = tokio::sync::mpsc::channel(1);
        let status = AudioMailbox::default();
        let worker = AudioWorker::new(
            computer(&[]),
            receiver,
            session,
            status.clone(),
            std::sync::Arc::default(),
        );
        (worker, session_receiver, status)
    }

    #[test]
    fn the_end_of_a_transmission_waits_for_room_in_the_session() -> TestResult {
        let (mut worker, mut session, _status) = worker();
        let frame = SessionCommand::TxFrame(VoiceFrame::silence());
        worker.session_tx.try_send(frame)?;
        worker.tx = Some(TxSource::Microphone);
        worker.end_transmission();
        assert!(worker.tx.is_none(), "no more frames");
        assert!(worker.pending_end.is_some(), "the queue is full");
        worker.flush_end();
        assert!(worker.pending_end.is_some(), "the queue is still full");
        assert!(
            matches!(session.try_recv()?, SessionCommand::TxFrame(_)),
            "the last frame, which filled the queue"
        );
        worker.flush_end();
        assert!(
            matches!(session.try_recv()?, SessionCommand::EndTx),
            "the end is sent"
        );
        assert!(worker.pending_end.is_none(), "it is sent once");
        Ok(())
    }

    #[test]
    fn a_stop_needs_no_place_in_the_queue_and_cancels_what_waits_there() -> TestResult {
        use super::{AudioCommand, AudioHandle};

        let (commands, receiver) = std::sync::mpsc::sync_channel(1);
        let control = std::sync::Arc::new(super::AudioControl::default());
        let handle = AudioHandle {
            cmd_tx: commands,
            control: std::sync::Arc::clone(&control),
            status: AudioMailbox::default(),
        };
        handle.send(AudioCommand::StartTx);
        handle.send(AudioCommand::StopTx);
        let queued = receiver.try_recv()?;
        assert_ne!(
            queued.generation,
            control
                .stop_generation
                .load(std::sync::atomic::Ordering::Acquire),
            "the start of the transmission is out of date"
        );
        handle.send(AudioCommand::StartRecording {
            directory: "unused".into(),
        });
        handle.send(AudioCommand::StopRecording);
        let queued = receiver.try_recv()?;
        assert_ne!(
            queued.recording_generation,
            control
                .recording_generation
                .load(std::sync::atomic::Ordering::Acquire),
            "the start of the recording is out of date"
        );
        handle.send(AudioCommand::PlayFile {
            path: "unused.wav".into(),
        });
        handle.send(AudioCommand::StopPlayback);
        let queued = receiver.try_recv()?;
        assert_ne!(
            queued.playback_generation,
            control
                .playback_generation
                .load(std::sync::atomic::Ordering::Acquire),
            "the start of the playback is out of date"
        );
        Ok(())
    }

    #[test]
    fn a_recording_is_complete_when_the_thread_has_ended() -> TestResult {
        static NEXT_TEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ticket = NEXT_TEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sextant-shutdown-{}-{ticket}.wav",
            std::process::id()
        ));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file.try_clone()?), WAV)?;
        for _ in 0..160 {
            writer.write_sample(123_i16)?;
        }
        let (mut worker, _session, status) = worker();
        worker.recorder = Some(super::Recording { writer, file });
        worker
            .control
            .shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        worker.run();
        assert!(worker.recorder.is_none(), "the recording is closed");
        assert!(
            status
                .drain()
                .iter()
                .any(|item| matches!(item, AudioStatus::Recording(false))),
            "the window learns of it"
        );
        let reader = hound::WavReader::open(&path)?;
        assert_eq!(reader.duration(), 160, "length in the header");
        drop(reader);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn a_recording_has_all_that_came_before_the_end() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (handle, status, queue) = AudioHandle::test_handle();
        handle.set_connected(Some("W1AW".parse()?));
        let (sender, mut session) = tokio::sync::mpsc::channel(8);
        let mut worker =
            AudioWorker::new(computer(&[]), queue.commands, sender, status, queue.control);
        worker.start_recording(directory.path());
        // All of this comes while the thread sleeps or opens a device.
        for command in [
            AudioCommand::RxStart,
            AudioCommand::RxFrame(VoiceFrame::silence()),
            AudioCommand::RxLost,
            AudioCommand::RxEnd,
            AudioCommand::TransmitSilence,
            AudioCommand::RxStart,
            AudioCommand::RxFrame(VoiceFrame::silence()),
        ] {
            handle.send(command);
        }
        worker
            .control
            .shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        worker.run();
        let recording = std::fs::read_dir(directory.path())?
            .next()
            .ok_or("there is no recording")??;
        assert_eq!(
            hound::WavReader::open(recording.path())?.duration(),
            3 * 160,
            "samples of three frames"
        );
        assert!(session.try_recv().is_err(), "no transmission begins");
        Ok(())
    }

    #[test]
    fn a_pacer_makes_up_for_a_late_turn_but_not_for_a_pause() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(start);
        for (milliseconds, passes) in [
            // The first frame at once, the next one 20 ms later.
            (0, true),
            (0, false),
            (19, false),
            (20, true),
            // The frame for 40 ms comes late, the one for 60 ms does not.
            (58, true),
            (59, false),
            (60, true),
            // The one for 80 ms is so late that another one would be due.
            (100, true),
            (100, false),
            (119, false),
            (120, true),
            // One frame for a long pause.
            (10_000, true),
            (10_000, false),
            (10_019, false),
            (10_020, true),
        ] {
            let now = start + Duration::from_millis(milliseconds);
            assert_eq!(pacer.take(now), passes, "after {milliseconds} ms");
        }
    }

    #[test]
    fn a_device_that_prefers_an_unknown_format_is_opened_with_another_one() -> TestResult {
        let default = cpal::SupportedStreamConfig::new(
            2,
            48_000,
            cpal::SupportedBufferSize::Unknown,
            SampleFormat::I32,
        );
        let range = |channels, minimum, maximum, format| {
            cpal::SupportedStreamConfigRange::new(
                channels,
                minimum,
                maximum,
                cpal::SupportedBufferSize::Unknown,
                format,
            )
        };
        let selected = select_supported_configuration(
            &default,
            [
                range(2, 8_000, 192_000, SampleFormat::I32),
                range(2, 44_100, 48_000, SampleFormat::I16),
                range(2, 44_100, 48_000, SampleFormat::U16),
            ],
        )
        .ok_or("no format")?;
        assert_eq!(selected.sample_format(), SampleFormat::I16);
        assert_eq!(selected.channels(), 2);
        assert_eq!(selected.sample_rate(), 48_000);
        assert!(
            select_supported_configuration(
                &default,
                [
                    range(9, 8_000, 48_000, SampleFormat::F32),
                    range(2, 1_000, 7_999, SampleFormat::I16),
                    range(2, 8_000, 48_000, SampleFormat::I32),
                ],
            )
            .is_none(),
            "nine channels, too low a rate and an unknown format"
        );
        Ok(())
    }

    #[test]
    fn a_refused_step_leaves_the_resampler_as_it_was() -> TestResult {
        let mut resampler = Resampler::new(48_000, 8_000, 960)?;
        let invalid = resampler.process(&[0.25; 959]);
        assert!(
            matches!(
                invalid,
                Err(rubato::ResampleError::InsufficientInputBufferSize { .. })
            ),
            "one sample is missing: {invalid:?}"
        );
        let mut fresh = Resampler::new(48_000, 8_000, 960)?;
        assert_eq!(
            resampler.process(&[0.25; 960])?,
            fresh.process(&[0.25; 960])?
        );
        Ok(())
    }

    /// At 8 kHz, a tone of 6500 Hz would come out as one of 1500 Hz if nothing
    /// removed it before.
    #[test]
    fn resampler_does_not_alias_6500hz_tone() -> TestResult {
        let chunk = 960_usize; // one 20 ms frame at 48 kHz
        let mut rs = Resampler::new(48_000, 8_000, chunk)?;

        let mut down: Vec<f32> = Vec::new();
        for c in 0..10_usize {
            let mut frame = Vec::with_capacity(chunk);
            for i in 0..chunk {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "at most 9600, which f32 represents exactly"
                )]
                let t = (c * chunk + i) as f32 / 48_000.0;
                frame.push(0.5 * (t * 2.0 * std::f32::consts::PI * 6500.0).sin());
            }
            down.extend(rs.process(&frame)?);
        }

        // How much of 1500 Hz there is.
        let mut re = 0.0_f32;
        let mut im = 0.0_f32;
        for (i, &s) in down.iter().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "at most about 1600, which f32 represents exactly"
            )]
            let t = i as f32 / 8_000.0;
            let phase = 2.0 * std::f32::consts::PI * 1500.0 * t;
            let real_component = s * phase.cos();
            re += real_component;
            let imaginary_component = s * phase.sin();
            im += imaginary_component;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "about 1600, which f32 represents exactly"
        )]
        let n_down = down.len().max(1) as f32;
        let alias_mag = re.hypot(im) / n_down;
        assert!(alias_mag < 0.05, "amplitude at 1500 Hz: {alias_mag:.4}");
        Ok(())
    }

    /// The way of a voice from one microphone through both resamplers and the
    /// codec to another speaker.
    #[test]
    fn a_voice_is_loud_enough_at_the_other_end() -> TestResult {
        use super::{AMBE_FRAME_SAMPLES, AMBE_SAMPLE_RATE};
        use mbelib_rs::{AmbeDecoder, AmbeEncoder};

        let hw_rate = 48_000_u32;
        let frame_hw = 960_usize; // 20 ms at 48 kHz
        let mut tx_rs = Resampler::new(hw_rate, AMBE_SAMPLE_RATE, frame_hw)?;
        let mut rx_rs = Resampler::new(AMBE_SAMPLE_RATE, hw_rate, AMBE_FRAME_SAMPLES)?;

        // Two seconds that sound like a voice: 130 Hz with vibrato and eight
        // harmonics, louder and softer like syllables.
        let n_frames = 100_usize;
        let total_hw = n_frames * frame_hw;
        let mut hw_input = Vec::with_capacity(total_hw);
        for i in 0..total_hw {
            #[expect(
                clippy::cast_precision_loss,
                reason = "at most 96000, which f32 represents exactly"
            )]
            let t = i as f32 / hw_rate as f32;
            let f0 = 25.0_f32.mul_add((t * 2.0 * std::f32::consts::PI * 5.0).sin(), 130.0);
            let mut s = 0.0_f32;
            for (k, amp) in [1.0_f32, 0.7, 0.5, 0.4, 0.3, 0.25, 0.2, 0.15]
                .iter()
                .enumerate()
            {
                #[expect(clippy::cast_precision_loss, reason = "at most 8")]
                let kf = (k + 1) as f32;
                s += amp * (t * 2.0 * std::f32::consts::PI * f0 * kf).sin();
            }
            let env = 0.3_f32.mul_add((t * 2.0 * std::f32::consts::PI * 3.0).sin().abs(), 0.4);
            hw_input.push(0.4 * env * s);
        }

        let mut enc = AmbeEncoder::new_with_lookahead();
        let mut wire: Vec<[u8; 9]> = Vec::with_capacity(n_frames);
        for f in 0..n_frames {
            let start = f * frame_hw;
            let chunk = hw_input.get(start..start + frame_hw).unwrap_or(&[]);
            let mut resampled = tx_rs.process(chunk)?;
            if resampled.len() < AMBE_FRAME_SAMPLES {
                resampled.resize(AMBE_FRAME_SAMPLES, 0.0);
            } else if resampled.len() > AMBE_FRAME_SAMPLES {
                resampled.truncate(AMBE_FRAME_SAMPLES);
            }
            wire.push(enc.encode_frame(&captured_pcm_frame(&resampled)?));
        }

        let mut dec = AmbeDecoder::new();
        let mut hw_output: Vec<f32> = Vec::with_capacity(total_hw);
        for ambe in &wire {
            let pcm = dec.decode_frame(ambe);
            let norm = pcm.map(sample_to_f32);
            hw_output.extend(rx_rs.process(&norm)?);
        }

        // Codec and resamplers are silent for the first frames. The codec
        // changes the phases, so only the loudness can be compared.
        let warmup = 8 * frame_hw;
        let body = hw_output.get(warmup..).unwrap_or(&[]);
        assert!(!body.is_empty(), "there is audio after the start");
        let sum_sq: f32 = body.iter().map(|&v| v * v).sum();
        #[expect(
            clippy::cast_precision_loss,
            reason = "at most 96000, which f32 represents exactly"
        )]
        let rms = (sum_sq / body.len() as f32).sqrt();
        let peak = body.iter().map(|&v| v.abs()).fold(0.0_f32, f32::max);
        assert!(rms > 0.02, "RMS level {rms:.4}");
        assert!(peak > 0.05, "peak level {peak:.4}");
        Ok(())
    }

    /// What a receiver reads from frames of a transmission.
    fn read_frames(
        collector: &mut SlowDataCollector,
        slow_data: &mut TxSlowData,
        sequence: &mut FrameSequence,
        frames: usize,
    ) -> Vec<SlowData> {
        let mut received = Vec::new();
        for _ in 0..frames {
            received.extend(collector.push(*sequence, slow_data.fragment(*sequence)));
            *sequence = sequence.next();
        }
        received.into_iter().filter_map(Result::ok).collect()
    }

    #[test]
    fn text_and_position_repeat_until_the_transmission_ends() -> TestResult {
        let text: SlowDataTextMessage = "CQ TEST".parse()?;
        let report = geo::position_report(40.5, -60.25, '>', "test").ok_or("a report")?;
        let line = geo::dprs_line(DprsSource::new("W1AW")?, &report);
        let mut slow_data = TxSlowData::default();
        slow_data.set(Some(text), Some(&report), "W1AW")?;

        let mut sequence = FrameSequence::ZERO;
        let round = 2 * (text.blocks().len() + line.blocks().len());
        let received = read_frames(
            &mut SlowDataCollector::new(),
            &mut slow_data,
            &mut sequence,
            // Two rounds, and room for the synchronization frames in them.
            2 * round + round / 10 + 1,
        );
        assert_eq!(
            received,
            [
                SlowData::Text(text),
                SlowData::Gps(line.clone()),
                SlowData::Text(text),
                SlowData::Gps(line),
            ],
            "both are read twice"
        );
        Ok(())
    }

    #[test]
    fn new_slow_data_starts_behind_the_block_in_progress() -> TestResult {
        let old: SlowDataTextMessage = "the old text".parse()?;
        let new: SlowDataTextMessage = "the new text".parse()?;
        for frames_before in 1..=21 {
            let mut collector = SlowDataCollector::new();
            let mut slow_data = TxSlowData::default();
            let mut sequence = FrameSequence::ZERO;
            slow_data.set(Some(old), None, "W1AW")?;
            let _old = read_frames(&mut collector, &mut slow_data, &mut sequence, frames_before);
            slow_data.set(Some(new), None, "W1AW")?;
            let received = read_frames(&mut collector, &mut slow_data, &mut sequence, 20);
            assert!(
                received.contains(&SlowData::Text(new)),
                "changed after {frames_before} frames: {received:?}"
            );
        }

        let ([old_block, ..], [new_block, ..]) = (old.blocks(), new.blocks());
        let mut slow_data = TxSlowData::default();
        slow_data.set(Some(old), None, "W1AW")?;
        let mut sequence = FrameSequence::ZERO.next();
        let begun = slow_data.fragment(sequence);
        slow_data.set(Some(new), None, "W1AW")?;
        let rest = [(); 3].map(|()| {
            sequence = sequence.next();
            slow_data.fragment(sequence)
        });
        let [old_first, old_second] = old_block.fragments();
        let [new_first, new_second] = new_block.fragments();
        assert_eq!(
            (begun, rest),
            (old_first, [old_second, new_first, new_second]),
            "the block in progress is sent to its end"
        );
        Ok(())
    }

    #[test]
    fn a_transmission_without_slow_data_sends_filler() -> TestResult {
        let mut slow_data = TxSlowData::default();
        slow_data.set(None, None, "W1AW")?;
        let mut sequence = FrameSequence::ZERO;
        for _ in 0..21 {
            assert_eq!(
                slow_data.fragment(sequence),
                slowdata::filler(sequence),
                "frame {}",
                sequence.get()
            );
            sequence = sequence.next();
        }
        Ok(())
    }

    use super::{CROSSFADE_SAMPLES, Frame, RxTailRouter, crossfade_frame};

    /// Stands in for the enhancer. It returns each frame `delay` frames late and
    /// with the opposite sign, which tells a test where a frame came from.
    struct FakeStream {
        delay: usize,
        /// Frames that were not returned yet.
        held: std::collections::VecDeque<Frame>,
    }

    impl FakeStream {
        const fn new(delay: usize) -> Self {
            Self {
                delay,
                held: std::collections::VecDeque::new(),
            }
        }
    }

    impl super::EnhanceStream for FakeStream {
        fn push(&mut self, frame: &Frame) -> Option<Frame> {
            self.held.push_back(frame.map(|sample| -sample));
            (self.held.len() > self.delay)
                .then(|| self.held.pop_front())
                .flatten()
        }

        fn finish(self) -> Vec<Frame> {
            self.held.into()
        }
    }

    /// A frame whose samples are all `v`.
    const fn frame_of(v: i16) -> Frame {
        [v; super::AMBE_FRAME_SAMPLES]
    }

    #[test]
    fn a_blend_begins_with_the_old_source_and_ends_with_the_new_one() -> TestResult {
        let mut frame = frame_of(-1000);
        let prev = frame_of(1000);
        crossfade_frame(&mut frame, &prev);
        assert_eq!(
            frame.first().copied(),
            Some(1000),
            "the first sample is all from the old source"
        );
        let past_ramp = frame.get(CROSSFADE_SAMPLES..).ok_or("ramp within frame")?;
        assert!(
            past_ramp.iter().all(|&s| s == -1000),
            "after the blend all is from the new source"
        );
        let mid = frame
            .get(CROSSFADE_SAMPLES / 2)
            .copied()
            .ok_or("mid sample")?;
        assert!(mid.abs() <= 1, "half of each source in the middle: {mid}");
        let ramp = frame.get(..CROSSFADE_SAMPLES).ok_or("ramp slice")?;
        assert!(
            ramp.windows(2).all(|w| w.first() >= w.last()),
            "no step back"
        );
        Ok(())
    }

    #[test]
    fn without_the_enhancer_frames_come_out_as_they_went_in() -> TestResult {
        let mut router: RxTailRouter<FakeStream> = RxTailRouter::new();
        router.start_stream(None);
        for v in [1000_i16, 2000, 3000] {
            router.push_frame(&frame_of(v));
            let served = router.next_frame().ok_or("the frame is ready")?;
            assert!(served.iter().all(|&s| s == v), "frame {v}");
            assert!(router.next_frame().is_none(), "one frame for each");
        }
        assert!(router.raw.is_empty(), "nothing is left");
        Ok(())
    }

    #[test]
    fn enhanced_from_its_start_a_transmission_waits_for_the_enhancer() -> TestResult {
        let mut router = RxTailRouter::new();
        router.start_stream(Some(FakeStream::new(3)));
        for (i, v) in [1000_i16, 2000, 3000].into_iter().enumerate() {
            router.push_frame(&frame_of(v));
            assert!(
                router.next_frame().is_none(),
                "frame {i}: the enhancer has returned nothing"
            );
        }
        router.push_frame(&frame_of(4000));
        let first = router.next_frame().ok_or("enhanced frame ready")?;
        assert!(
            first.iter().all(|&s| s == -1000),
            "the first frame, enhanced and without a blend"
        );
        assert_eq!(
            router.raw.len(),
            3,
            "the raw frames that the enhancer still has"
        );
        assert!(
            router.next_frame().is_none(),
            "the enhancer still has the next frame"
        );
        Ok(())
    }

    #[test]
    fn with_enough_raw_frames_the_change_to_the_enhancer_is_immediate() -> TestResult {
        let mut router: RxTailRouter<FakeStream> = RxTailRouter::new();
        router.start_stream(None);
        for v in [1000_i16, 2000] {
            router.push_frame(&frame_of(v));
            let served = router.next_frame().ok_or("raw serve")?;
            assert!(served.iter().all(|&s| s == v));
        }
        for v in [3000_i16, 4000, 5000, 6000] {
            router.push_frame(&frame_of(v));
        }
        router.enhance_on(FakeStream::new(3));
        let spliced = router.next_frame().ok_or("an enhanced frame")?;
        assert_eq!(
            spliced.first().copied(),
            Some(3000),
            "the blend begins with raw frame 3"
        );
        let past_ramp = spliced
            .get(CROSSFADE_SAMPLES..)
            .ok_or("ramp within frame")?;
        assert!(
            past_ramp.iter().all(|&s| s == -3000),
            "it ends with the same frame, enhanced"
        );
        assert_eq!(router.raw.len(), 3, "raw frame 3 is used up");
        Ok(())
    }

    #[test]
    fn without_raw_frames_the_change_comes_after_one_of_them_and_a_wait() -> TestResult {
        let mut router: RxTailRouter<FakeStream> = RxTailRouter::new();
        router.start_stream(None);
        for v in [1000_i16, 2000] {
            router.push_frame(&frame_of(v));
            let _served = router.next_frame().ok_or("raw serve")?;
        }
        router.enhance_on(FakeStream::new(2));
        assert!(router.next_frame().is_none(), "all frames were played");
        router.push_frame(&frame_of(3000));
        let grace = router.next_frame().ok_or("a raw frame")?;
        assert!(
            grace.iter().all(|&s| s == 3000),
            "raw frame 3 without a blend"
        );
        assert!(router.next_frame().is_none(), "only one raw frame");
        router.push_frame(&frame_of(4000));
        assert!(
            router.next_frame().is_none(),
            "the enhancer has returned nothing"
        );
        router.push_frame(&frame_of(5000));
        assert!(
            router.next_frame().is_none(),
            "enhanced frame 3 is dropped, since it was played raw"
        );
        router.push_frame(&frame_of(6000));
        let spliced = router.next_frame().ok_or("an enhanced frame")?;
        assert_eq!(
            spliced.first().copied(),
            Some(4000),
            "the blend begins with raw frame 4"
        );
        let past_ramp = spliced
            .get(CROSSFADE_SAMPLES..)
            .ok_or("ramp within frame")?;
        assert!(
            past_ramp.iter().all(|&s| s == -4000),
            "it ends with the same frame, enhanced"
        );
        Ok(())
    }

    #[test]
    fn the_change_back_to_raw_is_immediate() -> TestResult {
        let mut router = RxTailRouter::new();
        router.start_stream(Some(FakeStream::new(2)));
        for v in [1000_i16, 2000] {
            router.push_frame(&frame_of(v));
            assert!(router.next_frame().is_none(), "the enhancer has it");
        }
        router.push_frame(&frame_of(3000));
        let first = router.next_frame().ok_or("enhanced frame 1")?;
        assert!(first.iter().all(|&s| s == -1000), "enhanced frame 1");
        router.enhance_off();
        let spliced = router.next_frame().ok_or("raw frame 2")?;
        assert_eq!(
            spliced.first().copied(),
            Some(-2000),
            "the blend begins with enhanced frame 2"
        );
        let past_ramp = spliced
            .get(CROSSFADE_SAMPLES..)
            .ok_or("ramp within frame")?;
        assert!(
            past_ramp.iter().all(|&s| s == 2000),
            "it ends with the same frame, raw"
        );
        let next = router.next_frame().ok_or("raw frame 3")?;
        assert!(
            next.iter().all(|&s| s == 3000),
            "raw frame 3 without a blend"
        );
        Ok(())
    }

    /// Nothing was played, so nobody hears a pause.
    #[test]
    fn before_the_first_frame_the_router_waits_for_the_enhancer() -> TestResult {
        let mut router = RxTailRouter::new();
        router.start_stream(None);
        router.push_frame(&frame_of(1000));
        router.enhance_on(FakeStream::new(1));
        assert_eq!(router.next_frame(), None, "the enhancer has the frame");
        router.push_frame(&frame_of(2000));
        let first = router.next_frame().ok_or("an enhanced frame")?;
        assert_eq!(first, frame_of(-1000), "the first frame, enhanced");
        Ok(())
    }

    /// Whenever the enhancer is switched on, also just before the end.
    #[test]
    fn every_frame_is_played_once_and_in_order() {
        const FRAMES: i16 = 6;
        let play = |router: &mut RxTailRouter<FakeStream>, switch_on: i16| {
            let mut played = Vec::new();
            for number in 1..=FRAMES {
                if number == switch_on {
                    router.enhance_on(FakeStream::new(3));
                }
                router.push_frame(&frame_of(number));
                played.extend(std::iter::from_fn(|| router.next_frame()));
            }
            router.finish_stream();
            played.extend(std::iter::from_fn(|| router.next_frame()));
            // The last sample of a frame comes after a blend.
            let last_samples = played.iter().filter_map(|frame| frame.last());
            last_samples.map(|last| last.abs()).collect::<Vec<_>>()
        };
        let expected: Vec<i16> = (1..=FRAMES).collect();

        let mut router = RxTailRouter::new();
        router.start_stream(Some(FakeStream::new(3)));
        assert_eq!(play(&mut router, 0), expected, "enhanced from the start");
        for switch_on in 1..=FRAMES {
            router.start_stream(None);
            assert_eq!(
                play(&mut router, switch_on),
                expected,
                "switched on before frame {switch_on}"
            );
        }
        router.start_stream(None);
        assert_eq!(play(&mut router, 0), expected, "never enhanced");
    }
}
