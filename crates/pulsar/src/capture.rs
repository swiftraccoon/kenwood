// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Joins the packets of a connection to calls, without I/O and without a clock.
//!
//! A server sends one call at a time on a connection, so a [`CaptureManager`]
//! has at most one open call. Any packet of a call opens one, apart from a
//! terminator. The packet that says who calls whom can come later than the
//! first audio, or never.
//!
//! A call ends with a terminator, with the announcement of another call, after
//! a pause, or when the program ends it. The result is a
//! [`CompletedRecording`], which
//! [`Writer::write`](crate::writer::Writer::write) saves.

use std::net::SocketAddr;
use std::num::{NonZeroU64, NonZeroUsize};
use std::time::Duration;

use checked_newtype::forward_formats;
use chrono::{DateTime, Utc};
use dmr_rewind_core::{Callsign, DmrAudioSubtype, PacketFlags, TransportSequence, WireDmrId};

/// The number of AMBE+2 frames in an audio packet. Each has 20 ms of voice.
pub const AMBE_FRAMES_PER_PACKET: u64 = 3;
/// The number of AMBE+2 bytes in an audio packet.
pub const AMBE_BYTES_PER_PACKET: u64 = 27;

/// How many packets one call may have, at least 1.
///
/// The packets stay in memory until the call ends; this limits how many there
/// are. Audio packets, voice headers and embedded data count together, the
/// superheader and the terminator do not count. 20,000 audio packets are 20
/// minutes of voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureRecordLimit(NonZeroUsize);

impl CaptureRecordLimit {
    /// Accept a limit of at least one packet.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureRecordLimitError::Zero`], or
    /// [`CaptureRecordLimitError::TooLarge`] for a number that is no `usize`.
    pub fn new(count: u64) -> Result<Self, CaptureRecordLimitError> {
        let count = NonZeroU64::new(count).ok_or(CaptureRecordLimitError::Zero)?;
        let count = usize::try_from(count.get())
            .map_err(|_| CaptureRecordLimitError::TooLarge { count })?;
        let count = NonZeroUsize::new(count).ok_or(CaptureRecordLimitError::Zero)?;
        Ok(Self(count))
    }

    /// Return the number of packets.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

impl TryFrom<u64> for CaptureRecordLimit {
    type Error = CaptureRecordLimitError;
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<CaptureRecordLimit> for usize {
    fn from(value: CaptureRecordLimit) -> Self {
        value.get()
    }
}

forward_formats!(CaptureRecordLimit, get: Display, Binary, Octal, LowerHex, UpperHex);

/// When a packet arrived: the time of day and the reading of a steady clock.
///
/// The time of day goes into the metadata. The steady clock alone decides how
/// long a call has paused, so a change of the system time neither ends a call
/// nor keeps it open. All readings for one [`CaptureManager`] come from the
/// same clock. One that is earlier than the reading before counts as that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureTime {
    wall: DateTime<Utc>,
    elapsed: Duration,
}

impl CaptureTime {
    /// Combine a time of day with the time since any fixed moment.
    #[must_use]
    pub const fn new(wall: DateTime<Utc>, elapsed: Duration) -> Self {
        Self { wall, elapsed }
    }
    /// Return the time of day.
    #[must_use]
    pub const fn wall(self) -> DateTime<Utc> {
        self.wall
    }
    /// Return the reading of the steady clock.
    #[must_use]
    pub const fn elapsed(self) -> Duration {
        self.elapsed
    }
}

/// Why a [`CaptureRecordLimit`] was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CaptureRecordLimitError {
    /// The limit is zero.
    #[error("capture record count must be greater than zero")]
    Zero,
    /// The limit is no `usize` on this computer.
    #[error("capture record count {count} exceeds this platform's addressable capacity")]
    TooLarge {
        /// Rejected limit.
        count: NonZeroU64,
    },
}

/// Why a [`CaptureManager`] did not take a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureError {
    /// The call has as many packets as its limit allows. The whole call is
    /// dropped, and the next packet begins another one.
    #[error(
        "capture record limit {limit} exceeded after {retained_records} retained records; partial call was discarded"
    )]
    RecordLimitExceeded {
        /// The [`CaptureRecordLimit`].
        limit: usize,
        /// How many packets the call had.
        retained_records: usize,
    },
}

/// The kind of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    /// Call to a talkgroup.
    Group,
    /// Private call to a DMR ID.
    Private,
}

impl SessionType {
    /// Return `group` or `private`, as in the metadata.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Private => "private",
        }
    }
}

/// One side of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmrIdentity {
    /// DMR ID or talkgroup, or 0 if it is not known.
    pub id: WireDmrId,
    /// Call sign with its padding, or `None` if the packet has none. Only a
    /// superheader has call signs.
    pub callsign: Option<Callsign>,
}

/// Who calls whom, from a superheader or from full link control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperHeader {
    /// Call to a talkgroup or to a station.
    pub session_type: SessionType,
    /// The station that calls.
    pub source: DmrIdentity,
    /// The talkgroup or the station that is called.
    pub destination: DmrIdentity,
}

/// The connection over which a call came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOrigin {
    pub(crate) master: String,
    pub(crate) host: String,
    pub(crate) port: std::num::NonZeroU16,
    pub(crate) peer: SocketAddr,
    pub(crate) dmr_id: dmr_rewind::SubscriberId,
}

impl StreamOrigin {
    /// Combine the configuration of a server with the address that its host led
    /// to.
    #[must_use]
    pub fn new(master: &crate::config::MasterConfig, peer: SocketAddr) -> Self {
        Self {
            master: master.name().to_owned(),
            host: master.host().to_owned(),
            port: master.port(),
            peer,
            dmr_id: master.dmr_id(),
        }
    }
    /// Return the name that the user gave the server.
    #[must_use]
    pub fn master(&self) -> &str {
        &self.master
    }
    /// Return the configured host name or IP address.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }
    /// Return the configured UDP port.
    #[must_use]
    pub const fn port(&self) -> std::num::NonZeroU16 {
        self.port
    }
    /// Return the address and port of the server.
    #[must_use]
    pub const fn peer(&self) -> SocketAddr {
        self.peer
    }
    /// Return the DMR ID of the login.
    #[must_use]
    pub const fn dmr_id(&self) -> dmr_rewind::SubscriberId {
        self.dmr_id
    }
}

/// An audio packet as it arrived: 60 ms of voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacket {
    /// Sequence number of the datagram.
    pub transport_seq: TransportSequence,
    /// Flags of the datagram.
    pub flags: PacketFlags,
    /// Subtype of the packet.
    pub subtype: DmrAudioSubtype,
    /// Three AMBE+2 frames (mode 33) of 9 bytes.
    pub ambe: [u8; 27],
}

/// A voice header as it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceHeaderRecord {
    /// Sequence number of the datagram.
    pub transport_seq: TransportSequence,
    /// Flags of the datagram.
    pub flags: PacketFlags,
    /// Full link control.
    pub data: [u8; 12],
}

/// A terminator as it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminatorRecord {
    /// Sequence number of the datagram.
    pub transport_seq: TransportSequence,
    /// Flags of the datagram.
    pub flags: PacketFlags,
    /// Full link control, or `None` for an empty terminator.
    pub data: Option<[u8; 12]>,
}

/// Embedded data as they arrived. Pulsar does not interpret them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedLcRecord {
    /// Sequence number of the datagram.
    pub transport_seq: TransportSequence,
    /// Flags of the datagram.
    pub flags: PacketFlags,
    data: Vec<u8>,
}

impl EmbeddedLcRecord {
    pub(crate) fn from_event(event: dmr_rewind::EmbeddedDataEvent) -> Self {
        Self {
            transport_seq: event.metadata().sequence(),
            flags: event.metadata().flags(),
            data: event.into_data(),
        }
    }
    /// Accept up to [`MAX_PAYLOAD_LEN`](dmr_rewind_core::MAX_PAYLOAD_LEN) bytes.
    ///
    /// # Errors
    ///
    /// Returns [`dmr_rewind_core::CodecError::PayloadTooLong`] for more.
    pub fn new(
        transport_seq: TransportSequence,
        flags: PacketFlags,
        data: Vec<u8>,
    ) -> Result<Self, dmr_rewind_core::CodecError> {
        if data.len() > dmr_rewind_core::MAX_PAYLOAD_LEN {
            return Err(dmr_rewind_core::CodecError::PayloadTooLong {
                actual: data.len(),
                maximum: dmr_rewind_core::MAX_PAYLOAD_LEN,
            });
        }
        Ok(Self {
            transport_seq,
            flags,
            data,
        })
    }
    /// Return the bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Why a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// A terminator arrived.
    Terminator,
    /// No packet of the call arrived for the configured time.
    Inactivity,
    /// Another call began on the connection.
    Replaced,
    /// The connection ended during the call.
    Disconnect,
    /// The recorder was stopped during the call.
    Shutdown,
}

impl EndReason {
    /// Return the name in lower case, such as `terminator`, as in the metadata.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Terminator => "terminator",
            Self::Inactivity => "inactivity",
            Self::Replaced => "replaced",
            Self::Disconnect => "disconnect",
            Self::Shutdown => "shutdown",
        }
    }
}

/// Why a program ends a call with [`CaptureManager::finish`].
///
/// The two other values of [`EndReason`] come from packets only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// No packet of the call arrived for the configured time.
    Inactivity,
    /// The connection ended.
    Disconnect,
    /// The recorder is stopped.
    Shutdown,
}

impl From<FinishReason> for EndReason {
    fn from(value: FinishReason) -> Self {
        match value {
            FinishReason::Inactivity => Self::Inactivity,
            FinishReason::Disconnect => Self::Disconnect,
            FinishReason::Shutdown => Self::Shutdown,
        }
    }
}

/// A call that ended, with its packets in the order of their arrival.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedRecording {
    pub(crate) origin: StreamOrigin,
    pub(crate) header: Option<SuperHeader>,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) ended_at: DateTime<Utc>,
    pub(crate) end_reason: EndReason,
    pub(crate) audio_packets: Vec<AudioPacket>,
    pub(crate) voice_headers: Vec<VoiceHeaderRecord>,
    pub(crate) terminator: Option<TerminatorRecord>,
    pub(crate) embedded_lc: Vec<EmbeddedLcRecord>,
}

impl CompletedRecording {
    /// Return the connection over which the call came.
    #[must_use]
    pub const fn origin(&self) -> &StreamOrigin {
        &self.origin
    }
    /// Return who called whom, or `None` if no packet of the call said it.
    ///
    /// It can come from several packets, each of which adds what the ones
    /// before did not say.
    #[must_use]
    pub const fn header(&self) -> Option<&SuperHeader> {
        self.header.as_ref()
    }
    /// Return the time of the first packet.
    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }
    /// Return the time at which the call was ended.
    ///
    /// After [`EndReason::Inactivity`] this is later than the last packet, by the
    /// pause that ended the call.
    #[must_use]
    pub const fn ended_at(&self) -> DateTime<Utc> {
        self.ended_at
    }
    /// Return why the call ended.
    #[must_use]
    pub const fn end_reason(&self) -> EndReason {
        self.end_reason
    }
    /// Return the audio packets.
    #[must_use]
    pub fn audio_packets(&self) -> &[AudioPacket] {
        &self.audio_packets
    }
    /// Return the voice headers.
    #[must_use]
    pub fn voice_headers(&self) -> &[VoiceHeaderRecord] {
        &self.voice_headers
    }
    /// Return the terminator that ended the call.
    ///
    /// It can name other stations than [`Self::header`], which then keeps what
    /// the packets before said.
    #[must_use]
    pub const fn terminator(&self) -> Option<&TerminatorRecord> {
        self.terminator.as_ref()
    }
    /// Return the embedded data.
    #[must_use]
    pub fn embedded_lc(&self) -> &[EmbeddedLcRecord] {
        &self.embedded_lc
    }
    /// Return the number of audio packets.
    #[must_use]
    pub fn packet_count(&self) -> u64 {
        u64::try_from(self.audio_packets.len()).unwrap_or(u64::MAX)
    }

    /// Return the number of AMBE+2 frames, three in each audio packet.
    #[must_use]
    pub fn ambe_frame_count(&self) -> u64 {
        self.packet_count().saturating_mul(AMBE_FRAMES_PER_PACKET)
    }

    /// Return the number of AMBE+2 bytes, 27 in each audio packet.
    #[must_use]
    pub fn audio_byte_count(&self) -> u64 {
        self.packet_count().saturating_mul(AMBE_BYTES_PER_PACKET)
    }

    /// Return how many seconds of voice arrived, 0.06 in each audio packet.
    #[must_use]
    pub fn codec_duration_s(&self) -> f64 {
        Duration::from_millis(self.packet_count().saturating_mul(60)).as_secs_f64()
    }

    /// Return the seconds between [`Self::started_at`] and [`Self::ended_at`].
    ///
    /// They are 0 if the system time was set back by more than that.
    #[must_use]
    pub fn wall_duration_s(&self) -> f64 {
        self.ended_at
            .signed_duration_since(self.started_at)
            .to_std()
            .map_or(0.0, |duration| duration.as_secs_f64())
    }

    /// Return the sequence number of the first audio packet.
    #[must_use]
    pub fn first_transport_seq(&self) -> Option<TransportSequence> {
        self.audio_packets
            .first()
            .map(|packet| packet.transport_seq)
    }

    /// Return the sequence number of the last audio packet.
    #[must_use]
    pub fn last_transport_seq(&self) -> Option<TransportSequence> {
        self.audio_packets.last().map(|packet| packet.transport_seq)
    }
}

#[derive(Debug)]
struct OpenCall {
    header: Option<SuperHeader>,
    started_at: DateTime<Utc>,
    last_activity_at: CaptureTime,
    audio_packets: Vec<AudioPacket>,
    voice_headers: Vec<VoiceHeaderRecord>,
    terminator: Option<TerminatorRecord>,
    embedded_lc: Vec<EmbeddedLcRecord>,
}

impl OpenCall {
    const fn new(now: CaptureTime) -> Self {
        Self {
            header: None,
            started_at: now.wall,
            last_activity_at: now,
            audio_packets: Vec::new(),
            voice_headers: Vec::new(),
            terminator: None,
            embedded_lc: Vec::new(),
        }
    }

    const fn retained_record_count(&self) -> usize {
        self.audio_packets
            .len()
            .saturating_add(self.voice_headers.len())
            .saturating_add(self.embedded_lc.len())
    }
}

/// Joins the packets of one connection to calls.
///
/// ```
/// use std::time::Duration;
///
/// use chrono::{DateTime, Utc};
/// use dmr_rewind_core::{DmrAudioSubtype, PacketFlags};
/// use pulsar::capture::{
///     AudioPacket, CaptureManager, CaptureRecordLimit, CaptureTime, EndReason,
///     StreamOrigin,
/// };
/// # let config: pulsar::config::Config = r#"
/// # max_capture_records_per_call = 1
/// # [[master]]
/// # name = "example"
/// # host = "203.0.113.10"
/// # dmr_id = 3101234
/// # password_env = "PULSAR_PASSWORD"
/// # talkgroups = [91]
/// # "#.parse()?;
/// # let master = config.masters().first().ok_or("no server")?;
///
/// // `master` is a `MasterConfig`.
/// let origin = StreamOrigin::new(master, "203.0.113.10:54006".parse()?);
/// let mut calls = CaptureManager::new(origin, CaptureRecordLimit::new(20_000)?);
///
/// let start = CaptureTime::new(DateTime::<Utc>::UNIX_EPOCH, Duration::ZERO);
/// let voice = AudioPacket {
///     transport_seq: 42.into(),
///     flags: PacketFlags::NONE,
///     subtype: DmrAudioSubtype::new(0)?,
///     ambe: [0; 27],
/// };
/// calls.on_audio(voice, start)?;
///
/// // Nothing more arrives for three seconds.
/// let pause = Duration::from_secs(3);
/// let later = CaptureTime::new(start.wall() + pause, pause);
/// let call = calls.finish_if_inactive(later, pause).ok_or("still open")?;
/// assert_eq!(call.audio_packets(), [voice]);
/// assert_eq!(call.end_reason(), EndReason::Inactivity);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct CaptureManager {
    origin: StreamOrigin,
    record_limit: CaptureRecordLimit,
    open: Option<OpenCall>,
}

impl CaptureManager {
    /// Begin without an open call. The limit holds for each call.
    #[must_use]
    pub const fn new(origin: StreamOrigin, record_limit: CaptureRecordLimit) -> Self {
        Self {
            origin,
            record_limit,
            open: None,
        }
    }

    /// Take who calls whom, from a superheader or a voice header, and return the
    /// call that this ends.
    ///
    /// | Open call | Effect |
    /// | --- | --- |
    /// | none | a call begins |
    /// | one that nothing has named yet | it gets this header |
    /// | the same one | it gets the IDs and call signs that it lacks |
    /// | another one | it ends with [`EndReason::Replaced`], and a call begins |
    ///
    /// Two headers name the same call if its kind and both IDs are equal. An ID
    /// of 0 is one that is not known and equals every ID.
    pub fn on_super_header(
        &mut self,
        header: SuperHeader,
        now: CaptureTime,
    ) -> Option<CompletedRecording> {
        let Some(mut open) = self.open.take() else {
            let mut new_call = OpenCall::new(now);
            new_call.header = Some(header);
            self.open = Some(new_call);
            return None;
        };

        match open.header.as_mut() {
            None => {
                open.header = Some(header);
                open.last_activity_at = advance_time(open.last_activity_at, now);
                self.open = Some(open);
                None
            }
            Some(current) if same_call(current, &header) => {
                enrich_identity(&mut current.source, &header.source);
                enrich_identity(&mut current.destination, &header.destination);
                open.last_activity_at = advance_time(open.last_activity_at, now);
                self.open = Some(open);
                None
            }
            Some(_) => {
                let completed = self.complete(open, EndReason::Replaced, now.wall);
                let mut new_call = OpenCall::new(now);
                new_call.header = Some(header);
                self.open = Some(new_call);
                Some(completed)
            }
        }
    }

    /// Add an audio packet. A call begins if none is open.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::RecordLimitExceeded`] and drops the call when it
    /// has as many packets as the limit allows.
    pub fn on_audio(&mut self, packet: AudioPacket, now: CaptureTime) -> Result<(), CaptureError> {
        let open = self.open_for_record(now)?;
        open.audio_packets.push(packet);
        Ok(())
    }

    /// Add the bytes of a voice header. A call begins if none is open.
    ///
    /// The bytes do not name the call; pass their content to
    /// [`Self::on_super_header`] first.
    ///
    /// # Errors
    ///
    /// Returns the same error as [`Self::on_audio`].
    pub fn on_voice_header(
        &mut self,
        record: VoiceHeaderRecord,
        now: CaptureTime,
    ) -> Result<(), CaptureError> {
        let open = self.open_for_record(now)?;
        open.voice_headers.push(record);
        Ok(())
    }

    /// Add embedded data. A call begins if none is open.
    ///
    /// # Errors
    ///
    /// Returns the same error as [`Self::on_audio`].
    pub fn on_embedded_lc(
        &mut self,
        record: EmbeddedLcRecord,
        now: CaptureTime,
    ) -> Result<(), CaptureError> {
        let open = self.open_for_record(now)?;
        open.embedded_lc.push(record);
        Ok(())
    }

    /// Give the open call the header that a terminator has, if it has none, or
    /// the IDs that it lacks.
    ///
    /// Nothing changes if the terminator names another call.
    pub(crate) fn enrich_from_terminator(&mut self, header: SuperHeader) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(current) = open.header.as_mut() else {
            open.header = Some(header);
            return;
        };
        if same_call(current, &header) {
            enrich_identity(&mut current.source, &header.source);
            enrich_identity(&mut current.destination, &header.destination);
        }
    }

    /// End the open call with a terminator and return it, or `None` if no call is
    /// open.
    pub fn on_terminator(
        &mut self,
        record: TerminatorRecord,
        now: CaptureTime,
    ) -> Option<CompletedRecording> {
        let open = self.open.as_mut()?;
        open.last_activity_at = now;
        open.terminator = Some(record);
        let open = self.open.take()?;
        Some(self.complete(open, EndReason::Terminator, now.wall))
    }

    /// End the open call if its last packet is at least `hang` old, and return it.
    pub fn finish_if_inactive(
        &mut self,
        now: CaptureTime,
        hang: Duration,
    ) -> Option<CompletedRecording> {
        let inactive = self.open.as_ref().is_some_and(|open| {
            now.elapsed
                .checked_sub(open.last_activity_at.elapsed)
                .is_some_and(|elapsed| elapsed >= hang)
        });
        if inactive {
            self.finish(FinishReason::Inactivity, now)
        } else {
            None
        }
    }

    /// End the open call without a terminator and return it, or `None` if no call
    /// is open.
    pub fn finish(&mut self, reason: FinishReason, now: CaptureTime) -> Option<CompletedRecording> {
        let open = self.open.take()?;
        Some(self.complete(open, reason.into(), now.wall))
    }

    /// Return whether a call is open.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.open.is_some()
    }

    /// Return the time of the last packet of the open call.
    #[must_use]
    pub fn last_activity_at(&self) -> Option<DateTime<Utc>> {
        self.open.as_ref().map(|open| open.last_activity_at.wall)
    }

    fn open_for_record(&mut self, now: CaptureTime) -> Result<&mut OpenCall, CaptureError> {
        let retained_records = self
            .open
            .as_ref()
            .map_or(0, OpenCall::retained_record_count);
        if retained_records >= self.record_limit.get() {
            self.open = None;
            return Err(CaptureError::RecordLimitExceeded {
                limit: self.record_limit.get(),
                retained_records,
            });
        }
        let open = self.open.get_or_insert_with(|| OpenCall::new(now));
        open.last_activity_at = advance_time(open.last_activity_at, now);
        Ok(open)
    }

    fn complete(
        &self,
        open: OpenCall,
        end_reason: EndReason,
        ended_at: DateTime<Utc>,
    ) -> CompletedRecording {
        CompletedRecording {
            origin: self.origin.clone(),
            header: open.header,
            started_at: open.started_at,
            ended_at,
            end_reason,
            audio_packets: open.audio_packets,
            voice_headers: open.voice_headers,
            terminator: open.terminator,
            embedded_lc: open.embedded_lc,
        }
    }
}

fn same_call(current: &SuperHeader, incoming: &SuperHeader) -> bool {
    current.session_type == incoming.session_type
        && ids_compatible(current.source.id, incoming.source.id)
        && ids_compatible(current.destination.id, incoming.destination.id)
}

const fn ids_compatible(current: WireDmrId, incoming: WireDmrId) -> bool {
    current.get() == 0 || incoming.get() == 0 || current.get() == incoming.get()
}

fn enrich_identity(current: &mut DmrIdentity, incoming: &DmrIdentity) {
    if current.id.get() == 0 && incoming.id.get() != 0 {
        current.id = incoming.id;
    }
    if current
        .callsign
        .is_none_or(|value| value.to_trimmed_lossy().is_empty())
        && incoming
            .callsign
            .is_some_and(|value| !value.to_trimmed_lossy().is_empty())
    {
        current.callsign = incoming.callsign;
    }
}

fn advance_time(previous: CaptureTime, now: CaptureTime) -> CaptureTime {
    CaptureTime {
        wall: now.wall,
        elapsed: previous.elapsed.max(now.elapsed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    const TEST_RECORD_LIMIT: CaptureRecordLimit = match NonZeroUsize::new(100) {
        Some(limit) => CaptureRecordLimit(limit),
        None => unreachable!(),
    };

    fn t(milliseconds: i64) -> CaptureTime {
        CaptureTime::new(
            DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::milliseconds(milliseconds),
            Duration::from_millis(milliseconds.unsigned_abs()),
        )
    }

    fn origin() -> StreamOrigin {
        StreamOrigin {
            master: "BM-US".to_string(),
            host: "3103.master.brandmeister.network".to_string(),
            port: const { std::num::NonZeroU16::new(54_006).unwrap() },
            peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 54_006),
            dmr_id: const {
                match dmr_rewind::SubscriberId::new(3_101_234) {
                    Ok(value) => value,
                    Err(_) => unreachable!(),
                }
            },
        }
    }

    fn header(source: u32, destination: u32) -> SuperHeader {
        SuperHeader {
            session_type: SessionType::Group,
            source: DmrIdentity {
                id: WireDmrId::new(source),
                callsign: Some(Callsign::from_bytes(*b"W1AW      ")),
            },
            destination: DmrIdentity {
                id: WireDmrId::new(destination),
                callsign: Some(Callsign::from_bytes(*b"TG91      ")),
            },
        }
    }

    const fn audio(seq: u32) -> AudioPacket {
        AudioPacket {
            transport_seq: TransportSequence::new(seq),
            flags: PacketFlags::from_bits(0x1234),
            subtype: match DmrAudioSubtype::new(2) {
                Ok(value) => value,
                Err(_) => unreachable!(),
            },
            ambe: [0xA5; 27],
        }
    }

    const fn terminator(seq: u32) -> TerminatorRecord {
        TerminatorRecord {
            transport_seq: TransportSequence::new(seq),
            flags: PacketFlags::from_bits(0x4321),
            data: Some([0x5A; 12]),
        }
    }

    #[test]
    fn normal_call_preserves_packets_and_counts() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_super_header(header(310_123, 91), t(0)).is_none());
        assert_eq!(capture.on_audio(audio(10), t(20)), Ok(()));
        assert_eq!(capture.on_audio(audio(11), t(80)), Ok(()));
        let recording = capture.on_terminator(terminator(12), t(100));
        let Some(recording) = recording else {
            unreachable!("call was open");
        };
        assert_eq!(recording.end_reason, EndReason::Terminator);
        assert_eq!(recording.packet_count(), 2);
        assert_eq!(recording.ambe_frame_count(), 6);
        assert_eq!(recording.audio_byte_count(), 54);
        assert!((recording.codec_duration_s() - 0.12).abs() < f64::EPSILON);
        assert!((recording.wall_duration_s() - 0.1).abs() < f64::EPSILON);
        assert_eq!(
            recording.first_transport_seq(),
            Some(TransportSequence::new(10))
        );
        assert_eq!(
            recording.last_transport_seq(),
            Some(TransportSequence::new(11))
        );
        assert_eq!(recording.terminator, Some(terminator(12)));
        assert!(
            !capture.is_active(),
            "a normal terminator must leave no active call"
        );
    }

    #[test]
    fn audio_before_header_is_retained() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(7), t(0)), Ok(()));
        assert!(
            capture
                .on_super_header(header(310_123, 91), t(20))
                .is_none()
        );
        let recording = capture.on_terminator(terminator(8), t(60));
        assert!(
            matches!(recording, Some(ref value) if value.audio_packets == [audio(7)] && value.header.is_some()),
            "got {recording:?}"
        );
    }

    #[test]
    fn headerless_call_is_valid() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(7), t(0)), Ok(()));
        let recording = capture.finish(FinishReason::Disconnect, t(10));
        assert!(
            matches!(recording, Some(ref value) if value.header.is_none()),
            "got {recording:?}"
        );
    }

    #[test]
    fn identical_header_does_not_split_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        let announced = header(310_123, 91);
        assert!(capture.on_super_header(announced.clone(), t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        assert!(capture.on_super_header(announced, t(40)).is_none());
        assert_eq!(capture.on_audio(audio(2), t(60)), Ok(()));
        let recording = capture.on_terminator(terminator(3), t(80));
        assert!(
            matches!(recording, Some(ref value) if value.packet_count() == 2),
            "got {recording:?}"
        );
    }

    #[test]
    fn richer_callsigns_enrich_the_same_call_without_splitting() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        let mut sparse = header(310_123, 91);
        sparse.source.callsign = None;
        sparse.destination.callsign = None;
        assert!(capture.on_super_header(sparse, t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        assert!(
            capture
                .on_super_header(header(310_123, 91), t(40))
                .is_none()
        );
        assert_eq!(capture.on_audio(audio(2), t(60)), Ok(()));
        let recording = capture.on_terminator(terminator(3), t(80));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.packet_count() == 2
                        && value.header.as_ref().is_some_and(|item| {
                            item.source.callsign == Some(Callsign::from_bytes(*b"W1AW      "))
                                && item.destination.callsign == Some(Callsign::from_bytes(*b"TG91      "))
                        })
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn sparse_repeated_header_does_not_erase_callsigns() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_super_header(header(310_123, 91), t(0)).is_none());
        let mut sparse = header(310_123, 91);
        sparse.source.callsign = None;
        sparse.destination.callsign = None;
        assert!(capture.on_super_header(sparse, t(20)).is_none());
        let recording = capture.on_terminator(terminator(1), t(40));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.header.as_ref().is_some_and(|item| {
                        item.source.callsign == Some(Callsign::from_bytes(*b"W1AW      "))
                            && item.destination.callsign == Some(Callsign::from_bytes(*b"TG91      "))
                    })
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn zero_ids_are_missing_metadata_not_a_new_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_super_header(header(310_123, 91), t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        let sparse = SuperHeader {
            session_type: SessionType::Group,
            source: DmrIdentity {
                id: WireDmrId::new(0),
                callsign: None,
            },
            destination: DmrIdentity {
                id: WireDmrId::new(0),
                callsign: None,
            },
        };
        assert!(capture.on_super_header(sparse, t(40)).is_none());
        let recording = capture.on_terminator(terminator(2), t(60));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.packet_count() == 1
                        && value.header.as_ref().is_some_and(|item| {
                            item.source.id.get() == 310_123
                                && item.destination.id.get() == 91
                        })
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn real_ids_enrich_an_initial_zero_id_superheader() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        let sparse = SuperHeader {
            session_type: SessionType::Group,
            source: DmrIdentity {
                id: WireDmrId::new(0),
                callsign: Some(Callsign::from_bytes(*b"W1AW      ")),
            },
            destination: DmrIdentity {
                id: WireDmrId::new(0),
                callsign: None,
            },
        };
        assert!(capture.on_super_header(sparse, t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        assert!(
            capture
                .on_super_header(header(310_123, 91), t(40))
                .is_none()
        );
        let recording = capture.on_terminator(terminator(2), t(60));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.packet_count() == 1
                        && value.header.as_ref().is_some_and(|item| {
                            item.source.id.get() == 310_123
                                && item.source.callsign == Some(Callsign::from_bytes(*b"W1AW      "))
                                && item.destination.id.get() == 91
                        })
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn different_header_replaces_and_opens_new_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_super_header(header(310_123, 91), t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        let replaced = capture.on_super_header(header(310_999, 3100), t(40));
        assert!(
            matches!(replaced, Some(ref value) if value.end_reason == EndReason::Replaced && value.packet_count() == 1),
            "got {replaced:?}"
        );
        let current = capture.on_terminator(terminator(2), t(60));
        assert!(
            matches!(current, Some(ref value) if value.header.as_ref().is_some_and(|item| item.destination.id.get() == 3100)),
            "got {current:?}"
        );
    }

    #[test]
    fn terminator_identity_enriches_a_headerless_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(1), t(0)), Ok(()));
        capture.enrich_from_terminator(header(310_123, 91));

        let recording = capture.on_terminator(terminator(2), t(60));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.header.as_ref().is_some_and(|item| {
                        item.source.id.get() == 310_123 && item.destination.id.get() == 91
                    })
                        && value.packet_count() == 1
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn conflicting_terminator_identity_does_not_replace_the_current_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_super_header(header(310_123, 91), t(0)).is_none());
        assert_eq!(capture.on_audio(audio(1), t(20)), Ok(()));
        capture.enrich_from_terminator(header(310_999, 3100));

        let recording = capture.on_terminator(terminator(2), t(60));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.end_reason == EndReason::Terminator
                        && value.packet_count() == 1
                        && value.header.as_ref().is_some_and(|item| {
                            item.source.id.get() == 310_123 && item.destination.id.get() == 91
                        })
            ),
            "got {recording:?}"
        );
        assert!(
            !capture.is_active(),
            "the mismatched terminator must finalize the original call"
        );
    }

    #[test]
    fn voice_header_and_embedded_lc_open_and_survive() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        let voice = VoiceHeaderRecord {
            transport_seq: TransportSequence::new(4),
            flags: PacketFlags::from_bits(5),
            data: [7; 12],
        };
        let embedded = EmbeddedLcRecord {
            transport_seq: TransportSequence::new(8),
            flags: PacketFlags::from_bits(9),
            data: vec![11; 11],
        };
        assert_eq!(capture.on_voice_header(voice, t(0)), Ok(()));
        assert_eq!(capture.on_embedded_lc(embedded.clone(), t(20)), Ok(()));
        let ending = terminator(12);
        let recording = capture.on_terminator(ending, t(40));
        assert!(
            matches!(recording, Some(ref value) if value.voice_headers == [voice] && value.terminator == Some(ending) && value.embedded_lc == [embedded]),
            "got {recording:?}"
        );
    }

    #[test]
    fn shared_record_budget_accepts_the_exact_boundary() -> Result<(), CaptureRecordLimitError> {
        let limit = CaptureRecordLimit::new(3)?;
        let mut capture = CaptureManager::new(origin(), limit);
        let voice = VoiceHeaderRecord {
            transport_seq: TransportSequence::new(1),
            flags: PacketFlags::from_bits(2),
            data: [4; 12],
        };
        let embedded = EmbeddedLcRecord {
            transport_seq: TransportSequence::new(5),
            flags: PacketFlags::from_bits(6),
            data: vec![8; 10],
        };

        assert_eq!(capture.on_audio(audio(9), t(0)), Ok(()));
        assert_eq!(capture.on_voice_header(voice, t(20)), Ok(()));
        assert_eq!(capture.on_embedded_lc(embedded.clone(), t(40)), Ok(()));
        let recording = capture.on_terminator(terminator(10), t(60));

        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.audio_packets == [audio(9)]
                        && value.voice_headers == [voice]
                        && value.embedded_lc == [embedded]
                        && value.terminator == Some(terminator(10))
            ),
            "got {recording:?}"
        );
        Ok(())
    }

    #[test]
    fn next_record_over_the_shared_budget_discards_the_partial_call()
    -> Result<(), CaptureRecordLimitError> {
        let limit = CaptureRecordLimit::new(2)?;
        let mut capture = CaptureManager::new(origin(), limit);
        let embedded = EmbeddedLcRecord {
            transport_seq: TransportSequence::new(2),
            flags: PacketFlags::from_bits(3),
            data: vec![5; 10],
        };
        let voice = VoiceHeaderRecord {
            transport_seq: TransportSequence::new(6),
            flags: PacketFlags::from_bits(7),
            data: [9; 12],
        };

        assert_eq!(capture.on_audio(audio(1), t(0)), Ok(()));
        assert_eq!(capture.on_embedded_lc(embedded, t(20)), Ok(()));
        let overflow = capture.on_voice_header(voice, t(40));

        assert_eq!(
            overflow,
            Err(CaptureError::RecordLimitExceeded {
                limit: 2,
                retained_records: 2,
            })
        );
        assert!(
            !capture.is_active(),
            "overflow must discard rather than retain a truncated call"
        );
        assert!(
            capture.finish(FinishReason::Shutdown, t(60)).is_none(),
            "discarded partial content must not become a recording"
        );
        Ok(())
    }

    #[test]
    fn inactivity_obeys_last_event_and_clock_direction() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(1), t(1_000)), Ok(()));
        assert!(
            capture
                .finish_if_inactive(t(999), Duration::from_secs(3))
                .is_none()
        );
        assert!(
            capture
                .finish_if_inactive(t(3_999), Duration::from_secs(3))
                .is_none()
        );
        let recording = capture.finish_if_inactive(t(4_000), Duration::from_secs(3));
        assert!(
            matches!(recording, Some(ref value) if value.end_reason == EndReason::Inactivity),
            "got {recording:?}"
        );
    }

    #[test]
    fn terminator_without_open_call_is_ignored() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert!(capture.on_terminator(terminator(1), t(0)).is_none());
    }

    #[test]
    fn empty_wire_terminator_still_finalizes_the_call() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(1), t(0)), Ok(()));
        let empty = TerminatorRecord {
            data: None,
            ..terminator(2)
        };
        let recording = capture.on_terminator(empty, t(60));
        assert!(
            matches!(
                recording,
                Some(ref value)
                    if value.end_reason == EndReason::Terminator
                        && value.terminator == Some(empty)
            ),
            "got {recording:?}"
        );
    }

    #[test]
    fn timeout_finish_has_no_terminator_record() {
        let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
        assert_eq!(capture.on_audio(audio(1), t(0)), Ok(()));
        let recording = capture.finish_if_inactive(t(3_000), Duration::from_secs(3));
        assert!(
            matches!(recording, Some(ref value) if value.end_reason == EndReason::Inactivity && value.terminator.is_none()),
            "got {recording:?}"
        );
    }

    #[test]
    fn utc_adjustments_never_change_monotonic_inactivity() -> Result<(), CaptureError> {
        for shift in [-86_400, 86_400] {
            let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
            let initial = CaptureTime::new(DateTime::<Utc>::UNIX_EPOCH, Duration::from_secs(10));
            capture.on_audio(audio(1), initial)?;
            let shifted = DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::seconds(shift);
            assert!(
                capture
                    .finish_if_inactive(
                        CaptureTime::new(shifted, Duration::from_secs(12)),
                        Duration::from_secs(3)
                    )
                    .is_none()
            );
            let completed = capture.finish_if_inactive(
                CaptureTime::new(shifted, Duration::from_secs(13)),
                Duration::from_secs(3),
            );
            assert!(
                matches!(completed, Some(ref call) if call.end_reason() == EndReason::Inactivity && call.terminator().is_none()),
                "{completed:?}"
            );
            if let Some(call) = completed {
                assert_eq!(
                    call.wall_duration_s().to_bits(),
                    (Duration::from_secs(shift.unsigned_abs()).as_secs_f64()
                        * f64::from(shift > 0))
                    .to_bits()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn full_width_id_and_variable_embedded_body_are_preserved()
    -> Result<(), Box<dyn std::error::Error>> {
        for length in [0, 1, 9, 10, 11, dmr_rewind_core::MAX_PAYLOAD_LEN] {
            let record = EmbeddedLcRecord::new(
                u32::MAX.into(),
                PacketFlags::from_bits(u16::MAX),
                vec![0xA5; length],
            )?;
            let mut capture = CaptureManager::new(origin(), TEST_RECORD_LIMIT);
            let mut announced = header(u32::MAX, 0);
            announced.source.callsign = Some(Callsign::from_bytes([0xff; 10]));
            let _previous = capture.on_super_header(announced.clone(), t(0));
            capture.on_embedded_lc(record.clone(), t(1))?;
            let completed = capture
                .finish(FinishReason::Shutdown, t(2))
                .ok_or("missing capture")?;
            assert_eq!(completed.header(), Some(&announced));
            assert_eq!(completed.embedded_lc(), [record]);
            assert_eq!(
                completed
                    .embedded_lc()
                    .first()
                    .ok_or("missing embedded")?
                    .data()
                    .len(),
                length
            );
        }
        assert!(matches!(
            EmbeddedLcRecord::new(
                0.into(),
                PacketFlags::NONE,
                vec![0; dmr_rewind_core::MAX_PAYLOAD_LEN + 1]
            ),
            Err(dmr_rewind_core::CodecError::PayloadTooLong { .. })
        ));
        Ok(())
    }
}
