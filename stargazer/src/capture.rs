// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Joins the voice packets of a link to recordings, one for each transmission.
//!
//! Nothing here reads the clock, a socket or a file: the caller gives each
//! event with its time to the [`CaptureManager`], and saves the
//! [`CompletedRecording`]s with a [`Writer`](crate::writer::Writer).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::num::{NonZeroU64, NonZeroUsize};

use aprs::dprs::{DprsPacket, DprsSource};
use aprs::{AprsData, AprsPosition};
use chrono::{DateTime, Utc};
use dstar_gateway_core::{
    DstarHeader, FrameOrder, FrameSequence, GpsLine, SlowData, SlowDataCollector,
    SlowDataTextMessage, StreamId, VoiceFrame,
};

use crate::config::{Target, TargetKey};

/// Voice frames in a second.
const FRAMES_PER_SECOND: usize = 50;

/// How much of a transmission is recorded.
///
/// The frames of a transmission stay in memory until it ends, so the limit also
/// protects against a station that never stops sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaptureDurationLimit {
    seconds: NonZeroU64,
    frames: NonZeroUsize,
}

impl CaptureDurationLimit {
    /// A limit of this many seconds, which are 50 received frames each.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureLimitError`] for zero, and for more seconds than this
    /// system can count the frames of.
    pub fn new(seconds: u64) -> Result<Self, CaptureLimitError> {
        let seconds = NonZeroU64::new(seconds).ok_or(CaptureLimitError::Zero)?;
        let seconds_as_usize =
            usize::try_from(seconds.get()).map_err(|_| CaptureLimitError::TooLarge { seconds })?;
        let frames = seconds_as_usize
            .checked_mul(FRAMES_PER_SECOND)
            .and_then(NonZeroUsize::new)
            .ok_or(CaptureLimitError::TooLarge { seconds })?;
        if seconds
            .get()
            .checked_mul(50)
            .and_then(|count| count.checked_sub(1))
            .and_then(|count| count.checked_mul(20))
            .and_then(|count| count.checked_add(1))
            .is_none()
        {
            return Err(CaptureLimitError::TooLarge { seconds });
        }
        Ok(Self { seconds, frames })
    }

    /// The limit in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u64 {
        self.seconds.get()
    }

    /// The limit in voice frames of 20 ms.
    #[must_use]
    pub const fn as_frames(self) -> usize {
        self.frames.get()
    }
}

/// Why a number of seconds is no [`CaptureDurationLimit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CaptureLimitError {
    /// It is zero.
    #[error("the limit must be at least 1 second")]
    Zero,
    /// This system cannot count so many frames.
    #[error("a limit of {seconds} seconds is too large")]
    TooLarge {
        /// The number.
        seconds: NonZeroU64,
    },
}

/// How many transmissions of one link are recorded at the same time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConcurrentCaptureLimit(NonZeroUsize);

impl ConcurrentCaptureLimit {
    /// A limit of this many transmissions.
    ///
    /// # Errors
    ///
    /// Returns a [`ConcurrentCaptureLimitError`] for zero, and for more than
    /// this system can address.
    pub fn new(count: u64) -> Result<Self, ConcurrentCaptureLimitError> {
        let count = NonZeroU64::new(count).ok_or(ConcurrentCaptureLimitError::Zero)?;
        let count = usize::try_from(count.get())
            .map_err(|_| ConcurrentCaptureLimitError::TooLarge { count })?;
        let count = NonZeroUsize::new(count).ok_or(ConcurrentCaptureLimitError::Zero)?;
        Ok(Self(count))
    }

    /// The limit.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

/// Why a number is no [`ConcurrentCaptureLimit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConcurrentCaptureLimitError {
    /// It is zero.
    #[error("the limit must be at least 1")]
    Zero,
    /// This system cannot address so many.
    #[error("a limit of {count} is too large")]
    TooLarge {
        /// The number.
        count: NonZeroU64,
    },
}

/// A transmission began while as many as allowed were open. It is not recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "transmission {stream_id:04X} is one more than the {max_concurrent} that are recorded at the same time"
)]
pub struct CaptureCapacityError {
    /// The stream ID of the transmission.
    pub stream_id: u16,
    /// The limit.
    pub max_concurrent: usize,
}

/// Counts the frames that were lost between the received ones.
///
/// The recording, its audio, its features and the import all count with it, so
/// their times agree.
#[derive(Debug, Default)]
pub(crate) struct GapInference {
    order: FrameOrder,
}

impl GapInference {
    pub(crate) const fn new() -> Self {
        Self {
            order: FrameOrder::new(),
        }
    }

    /// How many frames were lost directly before the frame with this sequence
    /// byte.
    ///
    /// Zero for a frame that came late or twice. A byte above 20 is no frame
    /// number: nothing is lost before it, and the frame after it starts a new
    /// order.
    pub(crate) const fn missing_before(&mut self, seq: u8) -> u8 {
        if let Some(sequence) = FrameSequence::new(seq) {
            self.order.observe(sequence).missing()
        } else {
            self.order = FrameOrder::new();
            0
        }
    }
}

/// A voice frame as it was received, 20 ms of speech.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRecord {
    /// The sequence byte. A sender counts from 0 to 20 and starts again;
    /// another value is damage.
    pub seq: u8,
    /// The speech in AMBE.
    pub ambe: [u8; 9],
    /// The slow data beside the speech, scrambled as it was sent.
    pub slow_data: [u8; 3],
}

/// Why a recording ends where it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndReason {
    /// The station ended its transmission.
    Eot,
    /// No packet came any more, and none that says that the transmission is
    /// over.
    Inactivity,
    /// The link ended before the transmission.
    Disconnect,
    /// The recorder or the target was stopped before the transmission ended.
    Shutdown,
    /// The transmission was longer than the [`CaptureDurationLimit`]. The
    /// recording has its beginning.
    CaptureLimit,
}

impl EndReason {
    /// The name in the metadata of a recording.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eot => "eot",
            Self::Inactivity => "inactivity",
            Self::Disconnect => "disconnect",
            Self::Shutdown => "shutdown",
            Self::CaptureLimit => "capture_limit",
        }
    }
}

/// Where a transmission was heard, and over which connection it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOrigin {
    target: TargetKey,
    endpoint: Option<Target>,
    peer: Option<SocketAddr>,
}

impl StreamOrigin {
    /// Received over a link to this target, from this address.
    #[must_use]
    pub fn new(target: Target, peer: SocketAddr) -> Self {
        Self {
            target: target.key(),
            endpoint: Some(target),
            peer: Some(peer),
        }
    }
    /// Read from a file. The connection is not known.
    #[must_use]
    pub const fn imported(target: TargetKey) -> Self {
        Self {
            target,
            endpoint: None,
            peer: None,
        }
    }
    /// The reflector and the module.
    #[must_use]
    pub const fn target(&self) -> &TargetKey {
        &self.target
    }
    /// The target with its protocol and host. `None` for an imported recording.
    #[must_use]
    pub const fn endpoint(&self) -> Option<&Target> {
        self.endpoint.as_ref()
    }
    /// The address of the reflector. `None` for an imported recording.
    #[must_use]
    pub const fn peer(&self) -> Option<SocketAddr> {
        self.peer
    }
}

/// Where a station said that it is, in a D-PRS sentence of its slow data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DprsSeen {
    /// The station, by the sentence.
    pub source: DprsSource,
    /// Its place, symbol and comment.
    pub report: AprsPosition,
    /// The index in [`CompletedRecording::frames`] of the frame that completed
    /// the sentence.
    pub at_frame: usize,
}

/// A finished transmission. A [`Writer`](crate::writer::Writer) saves it.
#[derive(Debug, Clone)]
pub struct CompletedRecording {
    pub(crate) origin: StreamOrigin,
    pub(crate) stream_id: StreamId,
    pub(crate) header: Option<DstarHeader>,
    pub(crate) header_diagnostics: Vec<String>,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) ended_at: DateTime<Utc>,
    pub(crate) end_reason: EndReason,
    pub(crate) frames: Vec<FrameRecord>,
    pub(crate) gaps: u64,
    pub(crate) text: Option<String>,
    pub(crate) text_bytes: Option<[u8; 20]>,
    pub(crate) dprs: Vec<DprsSeen>,
}

impl CompletedRecording {
    /// How many frames were sent: those received and those lost.
    #[must_use]
    pub fn expected_frames(&self) -> u64 {
        u64::try_from(self.frames.len()).unwrap_or_else(|_| unreachable!("validated capture count"))
            + self.gaps
    }

    /// How long the audio is, in seconds: 0.02 for each frame that was sent.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a count of frames that f64 cannot hold is a recording of millions of years"
    )]
    pub fn duration_s(&self) -> f64 {
        self.expected_frames() as f64 * 0.02
    }

    /// The reflector, the module and the connection.
    #[must_use]
    pub const fn origin(&self) -> &StreamOrigin {
        &self.origin
    }
    /// The stream ID, which all packets of the transmission have in common.
    #[must_use]
    pub const fn stream_id(&self) -> StreamId {
        self.stream_id
    }
    /// The header with the callsigns. `None` if it was not received.
    #[must_use]
    pub const fn header(&self) -> Option<&DstarHeader> {
        self.header.as_ref()
    }
    /// What is unusual about the header, in words.
    #[must_use]
    pub fn header_diagnostics(&self) -> &[String] {
        &self.header_diagnostics
    }
    /// When the first packet came.
    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }
    /// When the recording ended. Packets can come late, so this is not
    /// [`Self::started_at`] plus [`Self::duration_s`].
    #[must_use]
    pub const fn ended_at(&self) -> DateTime<Utc> {
        self.ended_at
    }
    /// Why the recording ended.
    #[must_use]
    pub const fn end_reason(&self) -> EndReason {
        self.end_reason
    }
    /// The received frames, in the order in which they came.
    #[must_use]
    pub fn frames(&self) -> &[FrameRecord] {
        &self.frames
    }
    /// How many frames were lost, as the sequence bytes tell.
    #[must_use]
    pub const fn gaps(&self) -> u64 {
        self.gaps
    }
    /// The first text of the transmission, without the spaces at its end.
    /// `None` if there was none, or if it is empty or not printable ASCII.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }
    /// The bytes of the first text, also when they are not printable.
    #[must_use]
    pub const fn text_bytes(&self) -> Option<&[u8; 20]> {
        self.text_bytes.as_ref()
    }
    /// The positions that the station sent, in the order in which they came.
    #[must_use]
    pub fn dprs(&self) -> &[DprsSeen] {
        &self.dprs
    }
}

/// A transmission whose end has not come yet.
///
/// Received streams and imported packet logs are both put together with it.
#[derive(Debug)]
pub(crate) struct StreamCapture {
    pub(crate) header: Option<DstarHeader>,
    header_diagnostics: Vec<String>,
    started_at: DateTime<Utc>,
    pub(crate) frames: Vec<FrameRecord>,
    inference: GapInference,
    gaps: u64,
    slow_data: SlowDataCollector,
    text: Option<String>,
    text_bytes: Option<[u8; 20]>,
    dprs: Vec<DprsSeen>,
}

impl StreamCapture {
    pub(crate) const fn new(started_at: DateTime<Utc>) -> Self {
        Self {
            header: None,
            header_diagnostics: Vec::new(),
            started_at,
            frames: Vec::new(),
            inference: GapInference::new(),
            gaps: 0,
            slow_data: SlowDataCollector::new(),
            text: None,
            text_bytes: None,
            dprs: Vec::new(),
        }
    }

    /// Keep a header and what the decoder noted about it, unless one came
    /// before.
    pub(crate) fn set_header(&mut self, header: DstarHeader, diagnostics: Vec<String>) {
        if self.header.is_none() {
            self.header = Some(header);
            self.header_diagnostics = diagnostics;
        }
    }

    /// Add a frame, and read the text and the position that it completes.
    pub(crate) fn push_frame(&mut self, seq: u8, frame: &VoiceFrame) {
        self.gaps += u64::from(self.inference.missing_before(seq));
        self.frames.push(FrameRecord {
            seq,
            ambe: frame.ambe,
            slow_data: frame.slow_data,
        });

        // A byte above 20 is no frame number; the frame after it shows a gap.
        let Some(sequence) = FrameSequence::new(seq) else {
            return;
        };
        for received in self.slow_data.push(sequence, frame.slow_data) {
            match received {
                Ok(SlowData::Text(message)) => self.keep_first_text(message),
                Ok(SlowData::Gps(line)) => self.keep_report(&line),
                // The archived frames hold everything else and damaged data.
                Ok(_) | Err(_) => {}
            }
        }
    }

    fn keep_first_text(&mut self, message: SlowDataTextMessage) {
        if self.text_bytes.is_some() {
            return;
        }
        self.text_bytes = Some(*message.as_bytes());
        self.text = message
            .text()
            .ok()
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
    }

    /// Keep the place of the station, if the line that the last frame completed
    /// is a D-PRS sentence with it. The sentences of GPS receivers name no
    /// station and stay in the archived frames only.
    fn keep_report(&mut self, line: &GpsLine) {
        let packet = line
            .candidates()
            .find_map(|text| text.parse::<DprsPacket>().ok());
        if let Some(packet) = packet
            && let Ok(AprsData::Position(report)) = packet.data()
        {
            self.dprs.push(DprsSeen {
                source: packet.source().clone(),
                report,
                at_frame: self.frames.len().saturating_sub(1),
            });
        }
    }

    /// The recording of the finished transmission.
    pub(crate) fn complete(
        self,
        origin: StreamOrigin,
        stream_id: StreamId,
        end_reason: EndReason,
        ended_at: DateTime<Utc>,
    ) -> CompletedRecording {
        CompletedRecording {
            origin,
            stream_id,
            header: self.header,
            header_diagnostics: self.header_diagnostics,
            started_at: self.started_at,
            ended_at,
            end_reason,
            frames: self.frames,
            gaps: self.gaps,
            text: self.text,
            text_bytes: self.text_bytes,
            dprs: self.dprs,
        }
    }
}

/// Joins the voice events of one link to [`CompletedRecording`]s.
///
/// The stream ID of a packet tells its transmission. A transmission can begin
/// without its header, end without a last packet, and overlap others.
///
/// ```
/// use chrono::Utc;
/// use dstar_gateway_core::{StreamId, VoiceFrame};
/// use stargazer::capture::{
///     CaptureDurationLimit, CaptureManager, ConcurrentCaptureLimit, EndReason, StreamOrigin,
/// };
///
/// let mut captures = CaptureManager::new(
///     StreamOrigin::imported("REF030-C".parse()?),
///     CaptureDurationLimit::new(3600)?,
///     ConcurrentCaptureLimit::new(4)?,
/// );
/// let stream = StreamId::new(0x1234).ok_or("zero is no stream ID")?;
/// // The frames 2 and 3 got lost.
/// for seq in [0, 1, 4] {
///     captures.on_voice_frame(stream, seq, &VoiceFrame::silence(), Utc::now())?;
/// }
/// let recording = captures
///     .on_voice_end(stream, EndReason::Eot, Utc::now())
///     .ok_or("nothing was received")?;
/// assert_eq!((recording.frames().len(), recording.gaps()), (3, 2));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct CaptureManager {
    origin: StreamOrigin,
    limit: CaptureDurationLimit,
    concurrent_limit: ConcurrentCaptureLimit,
    open: HashMap<u16, StreamCapture>,
    limit_reached: HashSet<u16>,
}

impl CaptureManager {
    /// Record what comes from `origin`, within these limits.
    #[must_use]
    pub fn new(
        origin: StreamOrigin,
        limit: CaptureDurationLimit,
        concurrent_limit: ConcurrentCaptureLimit,
    ) -> Self {
        Self {
            origin,
            limit,
            concurrent_limit,
            open: HashMap::new(),
            limit_reached: HashSet::new(),
        }
    }

    /// A header came, with what the decoder noted about it.
    ///
    /// It begins a transmission, or belongs to one whose frames came first. A
    /// second header of the same transmission changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureCapacityError`] when as many transmissions as allowed
    /// are open. This one is not recorded.
    pub fn on_voice_start(
        &mut self,
        stream_id: StreamId,
        header: DstarHeader,
        diagnostics: Vec<String>,
        now: DateTime<Utc>,
    ) -> Result<(), CaptureCapacityError> {
        let raw_id = stream_id.get();
        if self.limit_reached.contains(&raw_id) {
            return Ok(());
        }
        if !self.open.contains_key(&raw_id) {
            self.ensure_capacity(raw_id)?;
        }
        self.open
            .entry(raw_id)
            .or_insert_with(|| StreamCapture::new(now))
            .set_header(header, diagnostics);
        Ok(())
    }

    /// A voice frame came. It begins a transmission if its header is missing.
    ///
    /// Returns a recording, with [`EndReason::CaptureLimit`], when the
    /// transmission already has as many frames as the limit allows. This frame
    /// and all later ones of the transmission are dropped.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureCapacityError`] when the frame begins a transmission
    /// and as many as allowed are open. This one is not recorded.
    pub fn on_voice_frame(
        &mut self,
        stream_id: StreamId,
        seq: u8,
        frame: &VoiceFrame,
        now: DateTime<Utc>,
    ) -> Result<Option<CompletedRecording>, CaptureCapacityError> {
        let raw_id = stream_id.get();
        if self.limit_reached.contains(&raw_id) {
            return Ok(None);
        }
        if self
            .open
            .get(&raw_id)
            .is_some_and(|capture| capture.frames.len() >= self.limit.as_frames())
        {
            let Some(capture) = self.open.remove(&raw_id) else {
                return Ok(None);
            };
            let _newly_limited = self.limit_reached.insert(raw_id);
            return Ok(Some(capture.complete(
                self.origin.clone(),
                stream_id,
                EndReason::CaptureLimit,
                now,
            )));
        }
        if !self.open.contains_key(&raw_id) {
            self.ensure_capacity(raw_id)?;
        }
        self.open
            .entry(raw_id)
            .or_insert_with(|| StreamCapture::new(now))
            .push_frame(seq, frame);
        Ok(None)
    }

    /// A transmission ended. Returns its recording, or `None` if nothing of it
    /// came or its recording was returned at the limit.
    pub fn on_voice_end(
        &mut self,
        stream_id: StreamId,
        end_reason: EndReason,
        now: DateTime<Utc>,
    ) -> Option<CompletedRecording> {
        let raw_id = stream_id.get();
        if self.limit_reached.remove(&raw_id) {
            return None;
        }
        let capture = self.open.remove(&raw_id)?;
        Some(capture.complete(self.origin.clone(), stream_id, end_reason, now))
    }

    /// The link ended. Returns the recordings of all open transmissions.
    pub fn finalize_all(
        &mut self,
        end_reason: EndReason,
        now: DateTime<Utc>,
    ) -> Vec<CompletedRecording> {
        self.limit_reached.clear();
        let mut done: Vec<CompletedRecording> = Vec::with_capacity(self.open.len());
        let drained: Vec<(u16, StreamCapture)> = self.open.drain().collect();
        for (raw_id, capture) in drained {
            if let Some(stream_id) = StreamId::new(raw_id) {
                done.push(capture.complete(self.origin.clone(), stream_id, end_reason, now));
            }
        }
        done
    }

    /// How many transmissions are open, with those whose rest is dropped.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.open.len() + self.limit_reached.len()
    }

    fn ensure_capacity(&self, stream_id: u16) -> Result<(), CaptureCapacityError> {
        if self.active_count() >= self.concurrent_limit.get() {
            Err(CaptureCapacityError {
                stream_id,
                max_concurrent: self.concurrent_limit.get(),
            })
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::{Callsign, HeaderFlags, SlowDataBlock, Suffix};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn origin() -> TestResult<StreamOrigin> {
        Ok(StreamOrigin::imported("REF030-C".parse()?))
    }

    fn header() -> DstarHeader {
        DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::from_wire_bytes(*b"D75 "),
        }
    }

    const fn sid(raw: u16) -> StreamId {
        match StreamId::new(raw) {
            Some(value) => value,
            None => unreachable!(),
        }
    }

    fn frame(seq: u8) -> VoiceFrame {
        VoiceFrame {
            ambe: [seq; 9],
            slow_data: [0x16, 0x29, 0xF5],
        }
    }

    fn limit(seconds: u64) -> TestResult<CaptureDurationLimit> {
        Ok(CaptureDurationLimit::new(seconds)?)
    }

    fn concurrent(count: u64) -> TestResult<ConcurrentCaptureLimit> {
        Ok(ConcurrentCaptureLimit::new(count)?)
    }

    fn manager() -> TestResult<CaptureManager> {
        Ok(CaptureManager::new(origin()?, limit(60)?, concurrent(4)?))
    }

    fn start(mgr: &mut CaptureManager, stream_id: StreamId) {
        assert!(
            mgr.on_voice_start(stream_id, header(), Vec::new(), t0())
                .is_ok(),
            "as few transmissions at once as the limit allows"
        );
    }

    fn receive(mgr: &mut CaptureManager, stream_id: StreamId, seq: u8, frame: &VoiceFrame) {
        assert!(
            matches!(mgr.on_voice_frame(stream_id, seq, frame, t0()), Ok(None)),
            "a transmission that is shorter than the limit"
        );
    }

    /// Receive the frames that carry these blocks, from frame 0 on.
    fn receive_blocks(mgr: &mut CaptureManager, stream_id: StreamId, blocks: &[SlowDataBlock]) {
        let mut sequence = FrameSequence::ZERO;
        for slow_data in blocks.iter().copied().flat_map(SlowDataBlock::fragments) {
            if sequence == FrameSequence::ZERO {
                receive(mgr, stream_id, 0, &frame(0));
                sequence = sequence.next();
            }
            let voice = VoiceFrame {
                ambe: [0; 9],
                slow_data,
            };
            receive(mgr, stream_id, sequence.get(), &voice);
            sequence = sequence.next();
        }
    }

    /// Receive 50 frames in order, from frame 0 on.
    fn receive_one_second(mgr: &mut CaptureManager, stream_id: StreamId) {
        let mut sequence = FrameSequence::ZERO;
        for _ in 0..50 {
            let seq = sequence.get();
            receive(mgr, stream_id, seq, &frame(seq));
            sequence = sequence.next();
        }
    }

    fn t0() -> DateTime<Utc> {
        DateTime::<Utc>::UNIX_EPOCH
    }

    #[test]
    fn gaps_come_from_frame_numbers_only() {
        let missing = |numbers: &[u8]| {
            let mut inference = GapInference::new();
            numbers
                .iter()
                .map(|&seq| inference.missing_before(seq))
                .collect::<Vec<_>>()
        };
        assert_eq!(missing(&[0, 1, 3]), [0, 0, 1], "2 is missing");
        assert_eq!(missing(&[19, 1]), [0, 2], "20 and 0 are missing");
        assert_eq!(missing(&[20, 0]), [0, 0], "0 follows 20");
        assert_eq!(missing(&[5, 5, 6]), [0, 0, 0], "5 came twice");
        assert_eq!(
            missing(&[5, 7, 6, 8]),
            [0, 1, 0, 0],
            "6 came late, and nothing is missing before it"
        );
        assert_eq!(
            missing(&[5, 200, 9, 255, 3]),
            [0, 0, 0, 0, 0],
            "a byte above 20 starts a new order"
        );
    }

    #[test]
    fn capture_duration_limit_is_exact_and_rejects_zero() -> TestResult {
        let one_second = limit(1)?;
        assert_eq!(one_second.as_seconds(), 1);
        assert_eq!(one_second.as_frames(), 50);
        assert_eq!(CaptureDurationLimit::new(0), Err(CaptureLimitError::Zero));
        assert_eq!(
            ConcurrentCaptureLimit::new(0),
            Err(ConcurrentCaptureLimitError::Zero)
        );
        assert!(CaptureDurationLimit::new(u64::MAX / 50).is_err());
        let maximum = (u64::try_from(usize::MAX)? / 50).min(u64::MAX / 1000);
        assert_eq!(CaptureDurationLimit::new(maximum)?.as_seconds(), maximum);
        assert!(matches!(
            CaptureDurationLimit::new(maximum + 1),
            Err(CaptureLimitError::TooLarge { .. })
        ));
        Ok(())
    }

    #[test]
    fn exact_capture_limit_can_still_end_normally() -> TestResult {
        let mut mgr = CaptureManager::new(origin()?, limit(1)?, concurrent(1)?);
        start(&mut mgr, sid(1));
        receive_one_second(&mut mgr, sid(1));

        let recording = mgr.on_voice_end(sid(1), EndReason::Eot, t0());
        assert!(
            matches!(recording, Some(ref value) if value.frames.len() == 50 && value.end_reason == EndReason::Eot),
            "a transmission of exactly the limit is complete: {recording:?}"
        );
        Ok(())
    }

    #[test]
    fn first_excess_frame_finalizes_visible_prefix_and_suppresses_tail() -> TestResult {
        let mut mgr = CaptureManager::new(origin()?, limit(1)?, concurrent(1)?);
        start(&mut mgr, sid(1));
        receive_one_second(&mut mgr, sid(1));

        let overflow = mgr.on_voice_frame(sid(1), 8, &frame(8), t0());
        assert!(
            matches!(overflow, Ok(Some(ref value)) if value.frames.len() == 50 && value.end_reason == EndReason::CaptureLimit),
            "the first frame beyond the limit gives the recording of the beginning: {overflow:?}"
        );
        assert_eq!(
            mgr.active_count(),
            1,
            "the rest of the transmission is dropped"
        );
        assert!(
            matches!(mgr.on_voice_frame(sid(1), 9, &frame(9), t0()), Ok(None)),
            "the rest does not begin a second recording"
        );
        start(&mut mgr, sid(1));
        assert!(
            mgr.on_voice_end(sid(1), EndReason::Eot, t0()).is_none(),
            "its recording was returned at the limit"
        );
        assert_eq!(mgr.active_count(), 0);
        start(&mut mgr, sid(1));
        assert_eq!(
            mgr.active_count(),
            1,
            "the stream ID can come again after the end"
        );
        Ok(())
    }

    #[test]
    fn concurrent_limit_rejects_new_id_and_inactivity_frees_capacity() -> TestResult {
        let mut mgr = CaptureManager::new(origin()?, limit(60)?, concurrent(1)?);
        start(&mut mgr, sid(1));
        let rejected = mgr.on_voice_start(sid(2), header(), Vec::new(), t0());
        assert_eq!(
            rejected,
            Err(CaptureCapacityError {
                stream_id: 2,
                max_concurrent: 1,
            })
        );
        let headerless_rejected = mgr.on_voice_frame(sid(2), 0, &frame(0), t0());
        assert!(
            matches!(
                headerless_rejected,
                Err(CaptureCapacityError {
                    stream_id: 2,
                    max_concurrent: 1,
                })
            ),
            "the limit holds also for a transmission without a header"
        );
        assert_eq!(mgr.active_count(), 1);

        assert!(
            mgr.on_voice_end(sid(1), EndReason::Inactivity, t0())
                .is_some(),
            "a transmission that ends without a last packet"
        );
        start(&mut mgr, sid(2));
        assert_eq!(mgr.active_count(), 1);
        Ok(())
    }

    #[test]
    fn happy_path_assembles_frames_in_order() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(0x04D2));
        for seq in 0..=4u8 {
            receive(&mut mgr, sid(0x04D2), seq, &frame(seq));
        }
        let rec = mgr
            .on_voice_end(sid(0x04D2), EndReason::Eot, t0())
            .ok_or("stream was open")?;
        assert_eq!(rec.frames.len(), 5);
        assert_eq!(rec.gaps, 0);
        assert_eq!(rec.expected_frames(), 5);
        assert!((rec.duration_s() - 0.1).abs() < 1e-9);
        assert_eq!(rec.end_reason, EndReason::Eot);
        assert!(rec.header.is_some());
        assert_eq!(mgr.active_count(), 0);
        Ok(())
    }

    #[test]
    fn seq_gap_is_counted_including_wrap() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        // The frames 20 and 0 are missing.
        for seq in [18u8, 19, 1] {
            receive(&mut mgr, sid(1), seq, &frame(seq));
        }
        let rec = mgr.on_voice_end(sid(1), EndReason::Eot, t0());
        assert!(
            matches!(rec, Some(ref r) if r.gaps == 2 && r.expected_frames() == 5),
            "got {rec:?}"
        );
        Ok(())
    }

    #[test]
    fn out_of_alphabet_seq_does_not_panic_or_count_gaps() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        for seq in [3u8, 200, 3, 0xFF, 4] {
            receive(&mut mgr, sid(1), seq, &frame(seq));
        }
        let rec = mgr.on_voice_end(sid(1), EndReason::Eot, t0());
        assert!(
            matches!(rec, Some(ref r) if r.frames.len() == 5 && r.gaps == 0),
            "a damaged sequence byte is kept and tells no gap: {rec:?}"
        );
        Ok(())
    }

    #[test]
    fn duplicate_seq_is_not_a_gap() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        for seq in [3u8, 3, 4] {
            receive(&mut mgr, sid(1), seq, &frame(seq));
        }
        let rec = mgr.on_voice_end(sid(1), EndReason::Eot, t0());
        assert!(matches!(rec, Some(ref r) if r.gaps == 0), "got {rec:?}");
        Ok(())
    }

    #[test]
    fn frames_before_header_open_a_capture_and_header_attaches() -> TestResult {
        let mut mgr = manager()?;
        receive(&mut mgr, sid(7), 0, &frame(0));
        receive(&mut mgr, sid(7), 1, &frame(1));
        assert_eq!(mgr.active_count(), 1);
        start(&mut mgr, sid(7));
        receive(&mut mgr, sid(7), 2, &frame(2));
        let rec = mgr.on_voice_end(sid(7), EndReason::Eot, t0());
        assert!(
            matches!(rec, Some(ref r) if r.frames.len() == 3 && r.header.is_some()),
            "the header joins the frames that came before it: {rec:?}"
        );
        Ok(())
    }

    #[test]
    fn never_headered_stream_completes_headerless() -> TestResult {
        let mut mgr = manager()?;
        receive(&mut mgr, sid(9), 0, &frame(0));
        let rec = mgr.on_voice_end(sid(9), EndReason::Inactivity, t0());
        assert!(
            matches!(rec, Some(ref r) if r.header.is_none()),
            "got {rec:?}"
        );
        Ok(())
    }

    #[test]
    fn interleaved_streams_stay_separate() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        start(&mut mgr, sid(2));
        receive(&mut mgr, sid(1), 0, &frame(0));
        receive(&mut mgr, sid(2), 0, &frame(0));
        receive(&mut mgr, sid(1), 1, &frame(1));
        assert_eq!(mgr.active_count(), 2);
        let r1 = mgr.on_voice_end(sid(1), EndReason::Eot, t0());
        assert!(
            matches!(r1, Some(ref r) if r.frames.len() == 2),
            "got {r1:?}"
        );
        assert_eq!(mgr.active_count(), 1);
        Ok(())
    }

    #[test]
    fn finalize_all_flushes_open_streams_with_reason() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        receive(&mut mgr, sid(1), 0, &frame(0));
        start(&mut mgr, sid(2));
        let recs = mgr.finalize_all(EndReason::Shutdown, t0());
        assert_eq!(recs.len(), 2);
        assert!(recs.iter().all(|r| r.end_reason == EndReason::Shutdown));
        assert_eq!(mgr.active_count(), 0);
        Ok(())
    }

    #[test]
    fn end_for_unknown_stream_is_none() -> TestResult {
        let mut mgr = manager()?;
        assert!(mgr.on_voice_end(sid(42), EndReason::Eot, t0()).is_none());
        Ok(())
    }

    #[test]
    fn text_message_is_collected_from_encoded_fragments() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        let message: SlowDataTextMessage = "Made-up text".parse()?;
        receive_blocks(&mut mgr, sid(1), &message.blocks());
        let rec = mgr
            .on_voice_end(sid(1), EndReason::Eot, t0())
            .ok_or("recording")?;
        assert_eq!(rec.text(), Some("Made-up text"), "the text");
        assert_eq!(
            rec.text_bytes(),
            Some(b"Made-up text        "),
            "its bytes as received"
        );
        Ok(())
    }

    #[test]
    fn a_first_text_that_is_not_ascii_is_kept_as_bytes() -> TestResult {
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        let mut invalid_bytes = *b"FIRST MESSAGE       ";
        invalid_bytes[0] = 0xB6;
        let invalid = SlowDataTextMessage::from_wire_bytes(invalid_bytes);
        let valid: SlowDataTextMessage = "later valid".parse()?;
        receive_blocks(
            &mut mgr,
            sid(1),
            &[invalid.blocks(), valid.blocks()].concat(),
        );
        let rec = mgr
            .on_voice_end(sid(1), EndReason::Eot, t0())
            .ok_or("recording")?;
        assert_eq!(rec.text(), None, "the first message is no printable text");
        assert_eq!(
            rec.text_bytes(),
            Some(&invalid_bytes),
            "a later message does not replace the first"
        );
        Ok(())
    }

    #[test]
    fn dprs_reports_are_kept_with_the_frame_that_completes_them() -> TestResult {
        const REPORT: &str = "$$CRCB607,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W#/Test";
        let mut mgr = manager()?;
        start(&mut mgr, sid(1));
        let blocks = [
            GpsLine::new("$GPGGA,,,,,,0,,,,,,,,*66")?.blocks(),
            GpsLine::new(&REPORT.replace("B607", "0000"))?.blocks(),
            // The line end before the report is damaged.
            GpsLine::new(&format!("$GPGGA,,,,,,0{REPORT}"))?.blocks(),
        ]
        .concat();
        receive_blocks(&mut mgr, sid(1), &blocks);
        let rec = mgr
            .on_voice_end(sid(1), EndReason::Eot, t0())
            .ok_or("recording")?;

        let [seen] = rec.dprs() else {
            return Err(format!("one report has a valid checksum: {:?}", rec.dprs()).into());
        };
        let packet: DprsPacket = REPORT.parse()?;
        assert_eq!(
            (&seen.source, AprsData::Position(seen.report.clone())),
            (packet.source(), packet.data()?),
            "the station and the position in the sentence"
        );
        assert_eq!(
            seen.at_frame,
            rec.frames().len() - 1,
            "the last frame completes the line"
        );
        Ok(())
    }
}
