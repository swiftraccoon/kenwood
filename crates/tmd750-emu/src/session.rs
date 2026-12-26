//! Sessions on a serial line that go the same way every time.
//!
//! A [`VirtualRadio`] answers requests from a model or from a recording, its
//! [`RadioBackend`]. It counts ticks that the caller advances, runs events at
//! their tick and keeps a trace. A [`RadioCheckpoint`] holds all of this and
//! can be saved. [`compare_scripted`] takes the same steps in two sessions and
//! finds the first difference.
//!
//! No firmware runs here: that a [`RadioProfile`] names a release does not make
//! the answers those of a radio.

use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tmd750_fw::artifact::Sha256Digest;
use tmd750_fw::hex;

use crate::error::{EmuError, Result};
use crate::protocol::{
    CaptureLog, FakeHeadServer, HeadState, MAX_LINE_BYTES, MAX_RESPONSE_BYTES, ReplayMode,
    ReplayResponder, SdCard,
};
use crate::util::save_json_record;

/// Number of scheduled events that a [`VirtualRadio`] can hold.
pub const MAX_SCHEDULED_EVENTS: usize = 64;
/// Number of trace entries that a [`VirtualRadio`] keeps, the newest ones.
pub const MAX_TRACE_ENTRIES: usize = 256;
/// Length in bytes that the text of an [`EventKind`] can have.
pub const MAX_EVENT_TEXT_BYTES: usize = MAX_LINE_BYTES;
/// Number of hexadecimal digits that a request or a response can have in a
/// [`TraceKind`], and length in bytes that the reason of a failure can have.
pub const MAX_TRACE_HEX_BYTES: usize = MAX_RESPONSE_BYTES * 2;

/// The firmware version of a [`RadioProfile`]. It changes no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FirmwareMode {
    /// Firmware 1.02.
    V102,
    /// Firmware 1.03.
    V103,
    /// Another version. [`RadioProfile::new`] refuses it.
    Unsupported,
}

impl FirmwareMode {
    /// `v102`, `v103` or `unsupported`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V102 => "v102",
            Self::V103 => "v103",
            Self::Unsupported => "unsupported",
        }
    }

    /// Whether a [`RadioProfile`] can have this version.
    #[must_use]
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

/// Name and digest of a firmware or of the files of a storage device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    label: String,
    digest: Sha256Digest,
}

#[derive(Serialize)]
struct IdentityRef<'a> {
    label: &'a str,
    digest: Sha256Digest,
}

#[derive(Deserialize)]
struct IdentityRaw {
    label: String,
    digest: Sha256Digest,
}

impl Serialize for Identity {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        IdentityRef {
            label: &self.label,
            digest: self.digest,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Identity {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = IdentityRaw::deserialize(deserializer)?;
        let identity = Self {
            label: raw.label,
            digest: raw.digest,
        };
        identity.validate().map_err(serde::de::Error::custom)?;
        Ok(identity)
    }
}

impl Identity {
    /// Take a name and a digest.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `label` is blank or longer than
    /// [`MAX_LINE_BYTES`].
    pub fn new(label: impl Into<String>, digest: Sha256Digest) -> Result<Self> {
        let identity = Self {
            label: label.into(),
            digest,
        };
        identity.validate()?;
        Ok(identity)
    }

    /// The name.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The digest.
    #[must_use]
    pub const fn digest(&self) -> Sha256Digest {
        self.digest
    }

    /// Check the name.
    ///
    /// # Errors
    /// Returns the error of [`Self::new`].
    pub fn validate(&self) -> Result<()> {
        if self.label.len() > MAX_LINE_BYTES {
            return Err(EmuError::InvalidPlan {
                reason: format!("identity label exceeds {MAX_LINE_BYTES} bytes"),
            });
        }
        if self.label.trim().is_empty() {
            return Err(EmuError::InvalidPlan {
                reason: "identity requires a non-empty label".to_owned(),
            });
        }
        Ok(())
    }
}

/// The firmware and the storage that a session is about.
///
/// A [`RadioCheckpoint`] can only be restored in a session with the same
/// profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioProfile {
    firmware: Identity,
    media: Identity,
    mode: FirmwareMode,
}

#[derive(Serialize)]
struct RadioProfileRef<'a> {
    firmware: &'a Identity,
    media: &'a Identity,
    mode: FirmwareMode,
}

#[derive(Deserialize)]
struct RadioProfileRaw {
    firmware: Identity,
    media: Identity,
    mode: FirmwareMode,
}

impl Serialize for RadioProfile {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        RadioProfileRef {
            firmware: &self.firmware,
            media: &self.media,
            mode: self.mode,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RadioProfile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RadioProfileRaw::deserialize(deserializer)?;
        let profile = Self {
            firmware: raw.firmware,
            media: raw.media,
            mode: raw.mode,
        };
        profile.validate().map_err(serde::de::Error::custom)?;
        Ok(profile)
    }
}

impl RadioProfile {
    /// Take a firmware, a storage and the version of the firmware.
    ///
    /// # Errors
    /// Returns [`EmuError::Unsupported`] for [`FirmwareMode::Unsupported`].
    pub fn new(firmware: Identity, media: Identity, mode: FirmwareMode) -> Result<Self> {
        let profile = Self {
            firmware,
            media,
            mode,
        };
        profile.validate()?;
        Ok(profile)
    }

    /// The firmware.
    #[must_use]
    pub const fn firmware(&self) -> &Identity {
        &self.firmware
    }

    /// The storage.
    #[must_use]
    pub const fn media(&self) -> &Identity {
        &self.media
    }

    /// The version of the firmware.
    #[must_use]
    pub const fn mode(&self) -> FirmwareMode {
        self.mode
    }

    /// Check both names and the version.
    ///
    /// # Errors
    /// Returns the errors of [`Identity::new`] and of [`Self::new`].
    pub fn validate(&self) -> Result<()> {
        self.firmware.validate()?;
        self.media.validate()?;
        if !self.mode.is_supported() {
            return Err(EmuError::Unsupported {
                feature: "firmware mode",
            });
        }
        Ok(())
    }

    /// The profile as JSON.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when it cannot be written as JSON.
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    /// Parse the JSON of a profile.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when `text` is no JSON, or when it is not that
    /// of a valid profile.
    pub fn from_json(text: &str) -> Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    /// Write the profile to a new file as JSON.
    ///
    /// The file gets its name when it is complete and on the disk.
    ///
    /// # Errors
    /// Returns [`EmuError::Save`] when the file exists or cannot be written, and
    /// the error of [`Self::to_json`].
    pub fn write_to_file(&self, path: &Path) -> Result<()> {
        save_json_record(path, self)
    }

    /// Read a file that [`Self::write_to_file`] wrote.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when the file cannot be opened,
    /// [`EmuError::Stream`] when it cannot be read or is no UTF-8 text,
    /// [`EmuError::InvalidCapture`] when it has more than 16 MiB, and the error
    /// of [`Self::from_json`].
    pub fn read_from_file(path: &Path) -> Result<Self> {
        let text = crate::util::read_record(path)?;
        Self::from_json(&text)
    }
}

/// What answers in a [`VirtualRadio`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RadioBackend {
    /// The model of `ex5240-head`.
    Modeled(FakeHeadServer),
    /// A recording.
    Recorded {
        /// The recording.
        responder: ReplayResponder,
        /// The card that events mount and unmount. No answer comes from it.
        sd: SdCard,
    },
}

#[derive(Debug)]
struct Exchange {
    response: Vec<u8>,
    skipped: usize,
}

impl RadioBackend {
    /// The model with a new [`HeadState`].
    #[must_use]
    pub fn modeled() -> Self {
        Self::Modeled(FakeHeadServer::new(HeadState::default()))
    }

    /// The model as it is.
    #[must_use]
    pub const fn modeled_with(server: FakeHeadServer) -> Self {
        Self::Modeled(server)
    }

    /// A recording with [`ReplayMode::Strict`].
    ///
    /// # Errors
    /// Returns the errors of [`ReplayResponder::new`].
    pub fn recorded(log: &CaptureLog) -> Result<Self> {
        Self::recorded_with_mode(log, ReplayMode::Strict)
    }

    /// A recording with `mode`.
    ///
    /// # Errors
    /// Returns the errors of [`ReplayResponder::new`].
    pub fn recorded_with_mode(log: &CaptureLog, mode: ReplayMode) -> Result<Self> {
        Ok(Self::Recorded {
            responder: ReplayResponder::with_mode(log, mode)?,
            sd: SdCard::new(),
        })
    }

    /// A recording and a card as they are.
    #[must_use]
    pub const fn recorded_with(responder: ReplayResponder, sd: SdCard) -> Self {
        Self::Recorded { responder, sd }
    }

    /// The card.
    #[must_use]
    pub const fn sd(&self) -> &SdCard {
        match self {
            Self::Modeled(server) => server.state().sd_card(),
            Self::Recorded { sd, .. } => sd,
        }
    }

    /// The card, to change it.
    pub const fn sd_mut(&mut self) -> &mut SdCard {
        match self {
            Self::Modeled(server) => server.state_mut().sd_card_mut(),
            Self::Recorded { sd, .. } => sd,
        }
    }

    /// The model, if this is one.
    #[must_use]
    pub const fn server(&self) -> Option<&FakeHeadServer> {
        match self {
            Self::Modeled(server) => Some(server),
            Self::Recorded { .. } => None,
        }
    }

    /// The model, to change it, if this is one.
    pub const fn server_mut(&mut self) -> Option<&mut FakeHeadServer> {
        match self {
            Self::Modeled(server) => Some(server),
            Self::Recorded { .. } => None,
        }
    }

    /// The recording, if this is one.
    #[must_use]
    pub const fn responder(&self) -> Option<&ReplayResponder> {
        match self {
            Self::Modeled(_) => None,
            Self::Recorded { responder, .. } => Some(responder),
        }
    }

    /// The recording, to change it, if this is one.
    pub const fn responder_mut(&mut self) -> Option<&mut ReplayResponder> {
        match self {
            Self::Modeled(_) => None,
            Self::Recorded { responder, .. } => Some(responder),
        }
    }

    /// Send a request and return the bytes of the response.
    ///
    /// The model takes one command, with or without a line end, and ends each
    /// line of its reply with CR LF. A recording compares the bytes as they are.
    ///
    /// # Errors
    /// A model returns the errors of [`FakeHeadServer::handle_line`], and
    /// [`EmuError::InvalidCapture`] for a request that is no UTF-8 text. A
    /// recording returns the error of [`ReplayResponder::respond_match`].
    pub fn send_bytes(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        let exchange = self.exchange_bytes(request)?;
        Ok(exchange.response)
    }

    /// Send a line and return the lines of the response, without line ends.
    ///
    /// Nothing is added to `line`: a recorded request matches only if it has no
    /// line end either.
    ///
    /// # Errors
    /// Returns the errors of [`Self::send_bytes`], and
    /// [`EmuError::InvalidCapture`] when the recorded response is no UTF-8 text.
    /// The recording stays where it is then.
    pub fn send_line(&mut self, line: &str) -> Result<Vec<String>> {
        let (lines, _exchange) = self.exchange_line(line)?;
        Ok(lines)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        match self {
            Self::Modeled(server) => server.state().validate(),
            Self::Recorded { responder, sd } => {
                responder.validate()?;
                sd.validate()
            }
        }
    }

    fn exchange_bytes(&mut self, request: &[u8]) -> Result<Exchange> {
        match self {
            Self::Modeled(server) => {
                let line =
                    std::str::from_utf8(request).map_err(|error| EmuError::InvalidCapture {
                        reason: format!("modeled request is not UTF-8: {error}"),
                    })?;
                let replies = server.handle_line(line.trim_end_matches(['\r', '\n']))?;
                let mut response = Vec::new();
                for reply in replies {
                    response.extend_from_slice(reply.as_bytes());
                    response.extend_from_slice(b"\r\n");
                }
                Ok(Exchange {
                    response,
                    skipped: 0,
                })
            }
            Self::Recorded { responder, .. } => {
                let (index, skipped, response) = responder.preview_match_response(request)?;
                if response.len() > MAX_RESPONSE_BYTES {
                    return Err(EmuError::InvalidCapture {
                        reason: format!("recorded response exceeds {MAX_RESPONSE_BYTES} bytes"),
                    });
                }
                let response_bytes = response.to_vec();
                responder.commit_match(index, skipped);
                Ok(Exchange {
                    response: response_bytes,
                    skipped,
                })
            }
        }
    }

    fn exchange_line(&mut self, line: &str) -> Result<(Vec<String>, Exchange)> {
        match self {
            Self::Modeled(server) => {
                let lines = server.handle_line(line)?;
                let mut response = Vec::new();
                for reply in &lines {
                    response.extend_from_slice(reply.as_bytes());
                    response.extend_from_slice(b"\r\n");
                }
                Ok((
                    lines,
                    Exchange {
                        response,
                        skipped: 0,
                    },
                ))
            }
            Self::Recorded { responder, .. } => {
                let (index, skipped, response) =
                    responder.preview_match_response(line.as_bytes())?;
                if response.len() > MAX_RESPONSE_BYTES {
                    return Err(EmuError::InvalidCapture {
                        reason: format!("recorded response exceeds {MAX_RESPONSE_BYTES} bytes"),
                    });
                }
                let text =
                    std::str::from_utf8(response).map_err(|error| EmuError::InvalidCapture {
                        reason: format!("recorded response is not UTF-8: {error}"),
                    })?;
                let lines: Vec<String> = text.lines().map(str::to_owned).collect();
                let response_bytes = response.to_vec();
                responder.commit_match(index, skipped);
                Ok((
                    lines,
                    Exchange {
                        response: response_bytes,
                        skipped,
                    },
                ))
            }
        }
    }

    /// Check at the end that no recorded exchange is left. A model always passes.
    ///
    /// # Errors
    /// Returns the error of [`ReplayResponder::finish`].
    pub fn finish(&self) -> Result<()> {
        match self {
            Self::Modeled(_) => Ok(()),
            Self::Recorded { responder, .. } => responder.finish(),
        }
    }
}

/// A clock that counts ticks. A tick has no length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualClock {
    now: u64,
}

impl VirtualClock {
    /// A clock at tick zero.
    #[must_use]
    pub const fn new() -> Self {
        Self { now: 0 }
    }

    /// The present tick.
    #[must_use]
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Go on by one tick, up to `u64::MAX`.
    pub const fn tick(&mut self) {
        self.now = self.now.saturating_add(1);
    }

    /// Go on by `ticks`, up to `u64::MAX`.
    pub const fn advance(&mut self, ticks: u64) {
        self.now = self.now.saturating_add(ticks);
    }
}

/// What a scheduled event does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    /// Send this line, as [`VirtualRadio::send_line`] does.
    SerialLine(String),
    /// Mount the card.
    SdMount,
    /// Unmount the card.
    SdUnmount,
    /// Do nothing but stand in the trace.
    Note(String),
}

#[derive(Serialize)]
enum EventKindRef<'a> {
    SerialLine(&'a str),
    SdMount,
    SdUnmount,
    Note(&'a str),
}

#[derive(Deserialize)]
enum EventKindRaw {
    SerialLine(String),
    SdMount,
    SdUnmount,
    Note(String),
}

impl Serialize for EventKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        match self {
            Self::SerialLine(line) => EventKindRef::SerialLine(line).serialize(serializer),
            Self::SdMount => EventKindRef::SdMount.serialize(serializer),
            Self::SdUnmount => EventKindRef::SdUnmount.serialize(serializer),
            Self::Note(note) => EventKindRef::Note(note).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for EventKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = EventKindRaw::deserialize(deserializer)?;
        let event = match raw {
            EventKindRaw::SerialLine(line) => Self::SerialLine(line),
            EventKindRaw::SdMount => Self::SdMount,
            EventKindRaw::SdUnmount => Self::SdUnmount,
            EventKindRaw::Note(note) => Self::Note(note),
        };
        event.validate().map_err(serde::de::Error::custom)?;
        Ok(event)
    }
}

impl EventKind {
    /// Check the length of the text.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when it is longer than
    /// [`MAX_EVENT_TEXT_BYTES`].
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::SerialLine(line) | Self::Note(line) if line.len() > MAX_EVENT_TEXT_BYTES => {
                Err(EmuError::InvalidCapture {
                    reason: format!("event payload exceeds {MAX_EVENT_TEXT_BYTES} bytes"),
                })
            }
            _ => Ok(()),
        }
    }
}

/// An event that waits for its tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledEvent {
    at: u64,
    sequence: u64,
    kind: EventKind,
}

impl ScheduledEvent {
    /// The tick at which it runs.
    #[must_use]
    pub const fn at(&self) -> u64 {
        self.at
    }

    /// The number that [`VirtualRadio::schedule`] returned. Of two events at the
    /// same tick, the one with the lower number runs first.
    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// What it does.
    #[must_use]
    pub const fn kind(&self) -> &EventKind {
        &self.kind
    }

    fn validate(&self) -> Result<()> {
        self.kind.validate()
    }
}

/// Something that happened in a [`VirtualRadio`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEntry {
    tick: u64,
    sequence: u64,
    kind: TraceKind,
}

impl TraceEntry {
    /// The tick at which it happened.
    #[must_use]
    pub const fn tick(&self) -> u64 {
        self.tick
    }

    /// Its number. Scheduled events and entries share one count.
    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// What happened.
    #[must_use]
    pub const fn kind(&self) -> &TraceKind {
        &self.kind
    }

    fn validate(&self) -> Result<()> {
        self.kind.validate()
    }
}

/// What a [`TraceEntry`] tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceKind {
    /// A request got its response.
    Serial {
        /// The request as hexadecimal digits.
        request_hex: String,
        /// The response as hexadecimal digits.
        response_hex: String,
        /// Number of recorded exchanges that were skipped to find it.
        skipped: usize,
    },
    /// An event ran. The exchange of an [`EventKind::SerialLine`] comes next.
    Event(EventKind),
    /// An event failed and waits for another try.
    EventFailed {
        /// The event.
        event: EventKind,
        /// The text of the error.
        reason: String,
    },
}

#[derive(Serialize)]
enum TraceKindRef<'a> {
    Serial {
        request_hex: &'a str,
        response_hex: &'a str,
        skipped: usize,
    },
    Event(&'a EventKind),
    EventFailed {
        event: &'a EventKind,
        reason: &'a str,
    },
}

#[derive(Deserialize)]
enum TraceKindRaw {
    Serial {
        request_hex: String,
        response_hex: String,
        skipped: usize,
    },
    Event(EventKind),
    EventFailed {
        event: EventKind,
        reason: String,
    },
}

impl Serialize for TraceKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        match self {
            Self::Serial {
                request_hex,
                response_hex,
                skipped,
            } => TraceKindRef::Serial {
                request_hex,
                response_hex,
                skipped: *skipped,
            }
            .serialize(serializer),
            Self::Event(event) => TraceKindRef::Event(event).serialize(serializer),
            Self::EventFailed { event, reason } => {
                TraceKindRef::EventFailed { event, reason }.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for TraceKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = TraceKindRaw::deserialize(deserializer)?;
        let kind = match raw {
            TraceKindRaw::Serial {
                request_hex,
                response_hex,
                skipped,
            } => Self::Serial {
                request_hex,
                response_hex,
                skipped,
            },
            TraceKindRaw::Event(event) => Self::Event(event),
            TraceKindRaw::EventFailed { event, reason } => Self::EventFailed { event, reason },
        };
        kind.validate().map_err(serde::de::Error::custom)?;
        Ok(kind)
    }
}

impl TraceKind {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Serial {
                request_hex,
                response_hex,
                ..
            } => {
                if request_hex.len() > MAX_TRACE_HEX_BYTES {
                    return Err(EmuError::InvalidCapture {
                        reason: format!("trace request hex exceeds {MAX_TRACE_HEX_BYTES} bytes"),
                    });
                }
                if response_hex.len() > MAX_TRACE_HEX_BYTES {
                    return Err(EmuError::InvalidCapture {
                        reason: format!("trace response hex exceeds {MAX_TRACE_HEX_BYTES} bytes"),
                    });
                }
                let _request = hex::decode(request_hex)?;
                let _response = hex::decode(response_hex)?;
                Ok(())
            }
            Self::Event(event) => event.validate(),
            Self::EventFailed { event, reason } => {
                event.validate()?;
                if reason.len() > MAX_TRACE_HEX_BYTES {
                    return Err(EmuError::InvalidCapture {
                        reason: format!("trace failure reason exceeds {MAX_TRACE_HEX_BYTES} bytes"),
                    });
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RadioState {
    backend: RadioBackend,
    clock: VirtualClock,
    queue: Vec<ScheduledEvent>,
    next_sequence: u64,
    trace: Vec<TraceEntry>,
}

/// Everything a [`VirtualRadio`] is made of at one moment: the profile, the
/// model or the recording with its position, the card, the clock, the waiting
/// events and the trace.
///
/// Events and entries of a restored session get the numbers that they would
/// have got without it. Files on the disk, a running QEMU and an emulated
/// processor are no part of a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioCheckpoint {
    version: u8,
    profile: RadioProfile,
    state: RadioState,
}

#[derive(Serialize)]
struct RadioCheckpointRef<'a> {
    version: u8,
    profile: &'a RadioProfile,
    state: &'a RadioState,
}

#[derive(Deserialize)]
struct RadioCheckpointRaw {
    version: u8,
    profile: RadioProfile,
    state: RadioState,
}

impl Serialize for RadioCheckpoint {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        RadioCheckpointRef {
            version: self.version,
            profile: &self.profile,
            state: &self.state,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RadioCheckpoint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RadioCheckpointRaw::deserialize(deserializer)?;
        let checkpoint = Self {
            version: raw.version,
            profile: raw.profile,
            state: raw.state,
        };
        checkpoint.validate().map_err(serde::de::Error::custom)?;
        Ok(checkpoint)
    }
}

impl RadioCheckpoint {
    /// The profile of the session.
    #[must_use]
    pub const fn profile(&self) -> &RadioProfile {
        &self.profile
    }

    /// The tick of the clock.
    #[must_use]
    pub const fn now(&self) -> u64 {
        self.state.clock.now()
    }

    /// The events that wait, the next one first.
    #[must_use]
    pub fn pending_events(&self) -> &[ScheduledEvent] {
        &self.state.queue
    }

    /// The trace, the oldest entry first.
    #[must_use]
    pub fn trace(&self) -> &[TraceEntry] {
        &self.state.trace
    }

    /// The model or the recording.
    #[must_use]
    pub const fn backend(&self) -> &RadioBackend {
        &self.state.backend
    }

    /// The checkpoint as JSON.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when it cannot be written as JSON.
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    /// Parse the JSON of a checkpoint.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when `text` is no JSON, or when it is not that
    /// of a valid checkpoint.
    pub fn from_json(text: &str) -> Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    fn validate(&self) -> Result<()> {
        self.profile.validate()?;
        if self.version != 1 {
            return Err(EmuError::InvalidCapture {
                reason: format!("unsupported checkpoint version {}", self.version),
            });
        }
        let state = &self.state;
        if state.queue.len() > MAX_SCHEDULED_EVENTS {
            return Err(EmuError::InvalidCapture {
                reason: format!("checkpoint queue exceeds {MAX_SCHEDULED_EVENTS} events"),
            });
        }
        if state.trace.len() > MAX_TRACE_ENTRIES {
            return Err(EmuError::InvalidCapture {
                reason: format!("checkpoint trace exceeds {MAX_TRACE_ENTRIES} entries"),
            });
        }
        if !state
            .queue
            .is_sorted_by_key(|event| (event.at, event.sequence))
        {
            return Err(EmuError::InvalidCapture {
                reason: "checkpoint queue is not ordered by (tick, sequence)".to_owned(),
            });
        }
        if !state
            .trace
            .is_sorted_by_key(|entry| (entry.tick, entry.sequence))
        {
            return Err(EmuError::InvalidCapture {
                reason: "checkpoint trace is not ordered by (tick, sequence)".to_owned(),
            });
        }
        let now = state.clock.now();
        let mut sequences = std::collections::BTreeSet::new();
        for event in &state.queue {
            event.validate()?;
            if event.at < now {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "checkpoint event at tick {} precedes current tick {now}",
                        event.at
                    ),
                });
            }
            if event.sequence >= state.next_sequence {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "checkpoint event sequence {} is not below next sequence {}",
                        event.sequence, state.next_sequence
                    ),
                });
            }
            if !sequences.insert(event.sequence) {
                return Err(EmuError::InvalidCapture {
                    reason: format!("checkpoint sequence {} is duplicated", event.sequence),
                });
            }
        }
        for entry in &state.trace {
            entry.validate()?;
            if entry.tick > now {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "checkpoint trace tick {} exceeds current tick {now}",
                        entry.tick
                    ),
                });
            }
            if entry.sequence >= state.next_sequence {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "checkpoint trace sequence {} is not below next sequence {}",
                        entry.sequence, state.next_sequence
                    ),
                });
            }
            if !sequences.insert(entry.sequence) {
                return Err(EmuError::InvalidCapture {
                    reason: format!("checkpoint sequence {} is duplicated", entry.sequence),
                });
            }
        }
        state.backend.validate()?;
        Ok(())
    }

    /// Write the checkpoint to a new file as JSON.
    ///
    /// The file gets its name when it is complete and on the disk.
    ///
    /// # Errors
    /// Returns [`EmuError::Save`] when the file exists or cannot be written,
    /// [`EmuError::InvalidCapture`] when it would have more than 16 MiB, and the
    /// error of [`Self::to_json`].
    pub fn write_to_file(&self, path: &Path) -> Result<()> {
        save_json_record(path, self)
    }

    /// Read a file that [`Self::write_to_file`] wrote.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when the file cannot be opened,
    /// [`EmuError::Stream`] when it cannot be read or is no UTF-8 text,
    /// [`EmuError::InvalidCapture`] when it has more than 16 MiB, and the error
    /// of [`Self::from_json`].
    pub fn read_from_file(path: &Path) -> Result<Self> {
        let text = crate::util::read_record(path)?;
        Self::from_json(&text)
    }
}

/// A session with a model or a recording.
///
/// A clone goes on alone from the same place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualRadio {
    profile: RadioProfile,
    state: RadioState,
}

impl VirtualRadio {
    /// Begin a session at tick zero.
    ///
    /// # Errors
    /// Returns the errors of [`RadioProfile::validate`].
    pub fn new(profile: RadioProfile, backend: RadioBackend) -> Result<Self> {
        profile.validate()?;
        Ok(Self {
            profile,
            state: RadioState {
                backend,
                clock: VirtualClock::new(),
                queue: Vec::new(),
                next_sequence: 0,
                trace: Vec::new(),
            },
        })
    }

    /// Begin a session with [`RadioBackend::modeled`].
    ///
    /// # Errors
    /// Returns the errors of [`Self::new`].
    pub fn modeled(profile: RadioProfile) -> Result<Self> {
        Self::new(profile, RadioBackend::modeled())
    }

    /// Begin a session with [`RadioBackend::recorded`].
    ///
    /// # Errors
    /// Returns the errors of [`Self::new`] and of [`ReplayResponder::new`].
    pub fn recorded(profile: RadioProfile, log: &CaptureLog) -> Result<Self> {
        Self::new(profile, RadioBackend::recorded(log)?)
    }

    /// The profile.
    #[must_use]
    pub const fn profile(&self) -> &RadioProfile {
        &self.profile
    }

    /// The model or the recording.
    #[must_use]
    pub const fn backend(&self) -> &RadioBackend {
        &self.state.backend
    }

    /// The model or the recording, to change it.
    pub const fn backend_mut(&mut self) -> &mut RadioBackend {
        &mut self.state.backend
    }

    /// The card.
    #[must_use]
    pub const fn sd(&self) -> &SdCard {
        self.state.backend.sd()
    }

    /// The card, to change it.
    pub const fn sd_mut(&mut self) -> &mut SdCard {
        self.state.backend.sd_mut()
    }

    /// The present tick.
    #[must_use]
    pub const fn now(&self) -> u64 {
        self.state.clock.now()
    }

    /// The events that wait, the next one first.
    #[must_use]
    pub fn pending_events(&self) -> &[ScheduledEvent] {
        &self.state.queue
    }

    /// The last [`MAX_TRACE_ENTRIES`] entries of the trace, the oldest first.
    #[must_use]
    pub fn trace(&self) -> &[TraceEntry] {
        &self.state.trace
    }

    /// Go on by one tick, as [`Self::advance`] does.
    ///
    /// # Errors
    /// Returns the errors of [`Self::advance`].
    pub fn tick(&mut self) -> Result<()> {
        self.advance(1)
    }

    /// Go on by `ticks` and run the events of this time in their order.
    ///
    /// The clock stops at the tick of an event that fails, and the event stays in
    /// the queue. `advance(0)` tries it again; the failed try has used up no
    /// recorded exchange.
    ///
    /// # Errors
    /// Returns the error of the event that failed, and
    /// [`EmuError::InvalidPlan`] when the count of the ticks or of the numbers is
    /// at its end.
    pub fn advance(&mut self, ticks: u64) -> Result<()> {
        let target = self
            .now()
            .checked_add(ticks)
            .ok_or_else(|| EmuError::InvalidPlan {
                reason: "virtual clock overflow".to_owned(),
            })?;
        while let Some(event) = self.state.queue.first().filter(|e| e.at <= target).cloned() {
            self.state.clock.now = event.at;
            self.execute_event(&event)?;
            let _done = self.state.queue.remove(0);
        }
        self.state.clock.now = target;
        Ok(())
    }

    /// Let an event wait for the tick `at`, counted from the start of the session.
    /// Returns the number of the event.
    ///
    /// Events at the same tick run in the order in which they were scheduled.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `at` has passed or
    /// [`MAX_SCHEDULED_EVENTS`] events wait, and the error of
    /// [`EventKind::validate`].
    pub fn schedule(&mut self, at: u64, event: EventKind) -> Result<u64> {
        event.validate()?;
        let now = self.state.clock.now();
        if at < now {
            return Err(EmuError::InvalidPlan {
                reason: format!("event scheduled at tick {at} is before current tick {now}"),
            });
        }
        if self.state.queue.len() >= MAX_SCHEDULED_EVENTS {
            return Err(EmuError::InvalidPlan {
                reason: format!("scheduled event queue is full at {MAX_SCHEDULED_EVENTS} events"),
            });
        }
        let sequence = self.allocate_sequence()?;
        let scheduled = ScheduledEvent {
            at,
            sequence,
            kind: event,
        };
        let position = self
            .state
            .queue
            .partition_point(|existing| (existing.at, existing.sequence) <= (at, sequence));
        self.state.queue.insert(position, scheduled);
        Ok(sequence)
    }

    /// Send a line, as [`RadioBackend::send_line`] does, and add it to the trace.
    ///
    /// # Errors
    /// Returns the errors of [`RadioBackend::send_line`], and
    /// [`EmuError::InvalidCapture`] for a line longer than [`MAX_LINE_BYTES`].
    pub fn send_line(&mut self, line: &str) -> Result<Vec<String>> {
        if line.len() > MAX_LINE_BYTES {
            return Err(EmuError::InvalidCapture {
                reason: format!("serial line exceeds {MAX_LINE_BYTES} bytes"),
            });
        }
        self.ensure_sequences(1)?;
        let (lines, exchange) = self.state.backend.exchange_line(line)?;
        let sequence = self.allocate_sequence()?;
        self.push_trace(
            sequence,
            TraceKind::Serial {
                request_hex: hex::encode(line.as_bytes()),
                response_hex: hex::encode(&exchange.response),
                skipped: exchange.skipped,
            },
        );
        Ok(lines)
    }

    /// Send a request, as [`RadioBackend::send_bytes`] does, and add it to the
    /// trace.
    ///
    /// # Errors
    /// Returns the errors of [`RadioBackend::send_bytes`], and
    /// [`EmuError::InvalidCapture`] for a request longer than
    /// [`MAX_LINE_BYTES`].
    pub fn send_bytes(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        if request.len() > MAX_LINE_BYTES {
            return Err(EmuError::InvalidCapture {
                reason: format!("serial request exceeds {MAX_LINE_BYTES} bytes"),
            });
        }
        self.ensure_sequences(1)?;
        let exchange = self.state.backend.exchange_bytes(request)?;
        let sequence = self.allocate_sequence()?;
        self.push_trace(
            sequence,
            TraceKind::Serial {
                request_hex: hex::encode(request),
                response_hex: hex::encode(&exchange.response),
                skipped: exchange.skipped,
            },
        );
        Ok(exchange.response)
    }

    /// Check at the end that no recorded exchange is left.
    ///
    /// # Errors
    /// Returns the error of [`RadioBackend::finish`].
    pub fn finish(&self) -> Result<()> {
        self.state.backend.finish()
    }

    /// Take a checkpoint.
    #[must_use]
    pub fn checkpoint(&self) -> RadioCheckpoint {
        RadioCheckpoint {
            version: 1,
            profile: self.profile.clone(),
            state: self.state.clone(),
        }
    }

    /// Go back to a checkpoint.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the checkpoint has another profile,
    /// or another recording or [`ReplayMode`], or belongs to a model where this
    /// is a recording. The session stays as it is.
    pub fn restore(&mut self, checkpoint: &RadioCheckpoint) -> Result<()> {
        checkpoint.validate()?;
        match (self.backend().responder(), checkpoint.backend().responder()) {
            (None, None) => {}
            (Some(a), Some(b)) if a.matches_recording(b) => {}
            _ => {
                return Err(EmuError::InvalidPlan {
                    reason: "checkpoint serial backend or recording differs".to_owned(),
                });
            }
        }
        if self.profile != checkpoint.profile {
            let reason = if self.profile.firmware != checkpoint.profile.firmware {
                "firmware identity does not match checkpoint"
            } else if self.profile.media != checkpoint.profile.media {
                "media identity does not match checkpoint"
            } else {
                "firmware mode does not match checkpoint"
            };
            return Err(EmuError::InvalidPlan {
                reason: reason.to_owned(),
            });
        }
        self.state.clone_from(&checkpoint.state);
        Ok(())
    }

    /// A second session that goes on from the same place, the same as a clone.
    #[must_use]
    pub fn fork(&self) -> Self {
        self.clone()
    }

    /// End the session, the same as dropping it.
    pub fn discard(self) {}

    fn ensure_sequences(&self, required: u64) -> Result<()> {
        let _next = self
            .state
            .next_sequence
            .checked_add(required)
            .ok_or_else(|| EmuError::InvalidPlan {
                reason: "sequence space is exhausted".to_owned(),
            })?;
        Ok(())
    }

    fn allocate_sequence(&mut self) -> Result<u64> {
        let sequence = self.state.next_sequence;
        let next_sequence = sequence
            .checked_add(1)
            .ok_or_else(|| EmuError::InvalidPlan {
                reason: "sequence space is exhausted".to_owned(),
            })?;
        self.state.next_sequence = next_sequence;
        Ok(sequence)
    }

    fn push_trace(&mut self, sequence: u64, kind: TraceKind) {
        let entry = TraceEntry {
            tick: self.state.clock.now,
            sequence,
            kind,
        };
        self.state.trace.push(entry);
        if self.state.trace.len() > MAX_TRACE_ENTRIES {
            let _removed = self.state.trace.remove(0);
        }
    }

    fn execute_event(&mut self, event: &ScheduledEvent) -> Result<()> {
        match &event.kind {
            EventKind::SerialLine(line) => {
                self.ensure_sequences(2)?;
                match self.state.backend.exchange_line(line) {
                    Ok((_lines, exchange)) => {
                        let event_sequence = self.allocate_sequence()?;
                        self.push_trace(event_sequence, TraceKind::Event(event.kind.clone()));
                        let serial_sequence = self.allocate_sequence()?;
                        self.push_trace(
                            serial_sequence,
                            TraceKind::Serial {
                                request_hex: hex::encode(line.as_bytes()),
                                response_hex: hex::encode(&exchange.response),
                                skipped: exchange.skipped,
                            },
                        );
                        Ok(())
                    }
                    Err(error) => {
                        let sequence = self.allocate_sequence()?;
                        self.push_trace(
                            sequence,
                            TraceKind::EventFailed {
                                event: event.kind.clone(),
                                reason: error.to_string(),
                            },
                        );
                        Err(error)
                    }
                }
            }
            EventKind::SdMount => {
                self.ensure_sequences(1)?;
                self.state.backend.sd_mut().mount();
                let sequence = self.allocate_sequence()?;
                self.push_trace(sequence, TraceKind::Event(event.kind.clone()));
                Ok(())
            }
            EventKind::SdUnmount => {
                self.ensure_sequences(1)?;
                self.state.backend.sd_mut().unmount();
                let sequence = self.allocate_sequence()?;
                self.push_trace(sequence, TraceKind::Event(event.kind.clone()));
                Ok(())
            }
            EventKind::Note(_) => {
                self.ensure_sequences(1)?;
                let sequence = self.allocate_sequence()?;
                self.push_trace(sequence, TraceKind::Event(event.kind.clone()));
                Ok(())
            }
        }
    }
}

/// A step that [`compare_scripted`] takes in both sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptStep {
    /// [`VirtualRadio::tick`].
    Tick,
    /// [`VirtualRadio::advance`].
    Advance(u64),
    /// [`VirtualRadio::send_line`].
    SendLine(String),
    /// [`VirtualRadio::send_bytes`].
    SendBytes(Vec<u8>),
    /// [`VirtualRadio::schedule`].
    Schedule {
        /// The tick at which the event runs.
        at: u64,
        /// What it does.
        event: EventKind,
    },
}

/// What a [`ScriptStep`] returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    /// Nothing, after [`ScriptStep::Tick`] and [`ScriptStep::Advance`].
    Unit,
    /// The lines of the response.
    Lines(Vec<String>),
    /// The bytes of the response.
    Bytes(Vec<u8>),
    /// The number of the event.
    Sequence(u64),
    /// The text of the error.
    Error(String),
}

/// The first difference that [`compare_scripted`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Divergence {
    step: usize,
    tick: u64,
    candidate_tick: u64,
    field: String,
    detail: String,
}

impl Divergence {
    /// Index of the step from zero. It is the number of steps when all of them
    /// went the same way and recorded exchanges are left.
    #[must_use]
    pub const fn step(&self) -> usize {
        self.step
    }

    /// The tick of the first session.
    #[must_use]
    pub const fn tick(&self) -> u64 {
        self.tick
    }

    /// The tick of the second session.
    #[must_use]
    pub const fn candidate_tick(&self) -> u64 {
        self.candidate_tick
    }

    /// What differs: `outcome`, `clock`, `queue`, `trace`, `sequence` (the next
    /// number), `backend` (the state of the model), `backend.cursor` (the
    /// position in the recording), `backend.sd` (the card) or `finish` (the
    /// check for exchanges that are left).
    #[must_use]
    pub fn field(&self) -> &str {
        &self.field
    }

    /// The difference in words, with both values.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// What [`compare_scripted`] can compare besides answers, clock, events and
/// trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparisonScope {
    /// Both sessions have a model: its whole [`HeadState`].
    Modeled,
    /// Both sessions have a recording: the position in it and the card.
    Recorded,
    /// One has a model and the other a recording: nothing.
    Mixed,
}

impl ComparisonScope {
    /// Whether it is more than nothing.
    #[must_use]
    pub const fn compares_device_state(self) -> bool {
        !matches!(self, Self::Mixed)
    }
}

/// What [`compare_scripted`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparisonReport {
    stock: RadioProfile,
    candidate: RadioProfile,
    steps: usize,
    scope: ComparisonScope,
    first_divergence: Option<Divergence>,
}

impl ComparisonReport {
    /// The profile of the first session.
    #[must_use]
    pub const fn stock(&self) -> &RadioProfile {
        &self.stock
    }

    /// The profile of the second session.
    #[must_use]
    pub const fn candidate(&self) -> &RadioProfile {
        &self.candidate
    }

    /// Number of steps that were taken, with the one that differs.
    #[must_use]
    pub const fn steps(&self) -> usize {
        self.steps
    }

    /// What could be compared of the models or recordings.
    #[must_use]
    pub const fn scope(&self) -> ComparisonScope {
        self.scope
    }

    /// The first difference, if there is one.
    #[must_use]
    pub const fn first_divergence(&self) -> Option<&Divergence> {
        self.first_divergence.as_ref()
    }

    /// Whether no difference was found.
    #[must_use]
    pub const fn matches(&self) -> bool {
        self.first_divergence.is_none()
    }
}

/// Take the same steps in two sessions, for example one with a recording of the
/// original firmware (`stock`) and one of a changed firmware (`candidate`), and
/// report the first difference.
///
/// After each step the answer, the clock, the waiting events and the trace are
/// compared, and what [`ComparisonScope`] says. A step that fails counts as a
/// difference even if it fails in both sessions, and so do recorded exchanges
/// that are left at the end.
///
/// ```
/// use tmd750_emu::session::{
///     FirmwareMode, Identity, RadioProfile, ScriptStep, VirtualRadio, compare_scripted,
/// };
/// use tmd750_emu::{CaptureLog, SerialExchange};
/// use tmd750_fw::artifact::ArtifactDigest;
///
/// let digest = ArtifactDigest::of_bytes(b"example").sha256;
/// let profile = RadioProfile::new(
///     Identity::new("firmware", digest)?,
///     Identity::new("storage", digest)?,
///     FirmwareMode::V102,
/// )?;
/// let session = |reply: &[u8]| {
///     let mut log = CaptureLog::new();
///     log.push(SerialExchange::new(None, b"ping", reply)?)?;
///     VirtualRadio::recorded(profile.clone(), &log)
/// };
/// let script = [ScriptStep::Tick, ScriptStep::SendBytes(b"ping".to_vec())];
/// let report = compare_scripted(&mut session(b"pong")?, &mut session(b"other")?, &script);
/// let difference = report.first_divergence().ok_or("no difference")?;
/// assert_eq!((difference.step(), difference.field()), (1, "outcome"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use]
pub fn compare_scripted(
    stock: &mut VirtualRadio,
    candidate: &mut VirtualRadio,
    script: &[ScriptStep],
) -> ComparisonReport {
    let scope = comparison_scope(stock.backend(), candidate.backend());
    for (step_index, step) in script.iter().enumerate() {
        let stock_outcome = run_step(stock, step);
        let candidate_outcome = run_step(candidate, step);
        if stock_outcome != candidate_outcome || matches!(stock_outcome, StepOutcome::Error(_)) {
            return ComparisonReport {
                stock: stock.profile().clone(),
                candidate: candidate.profile().clone(),
                steps: step_index.saturating_add(1),
                scope,
                first_divergence: Some(divergence(
                    step_index,
                    stock,
                    candidate,
                    "outcome",
                    format!("stock {stock_outcome:?}, candidate {candidate_outcome:?}"),
                )),
            };
        }
        if let Some((field, detail)) = compare_state(&stock.state, &candidate.state, scope) {
            return ComparisonReport {
                stock: stock.profile().clone(),
                candidate: candidate.profile().clone(),
                steps: step_index.saturating_add(1),
                scope,
                first_divergence: Some(divergence(step_index, stock, candidate, field, detail)),
            };
        }
    }
    let stock_finish = stock.finish();
    let candidate_finish = candidate.finish();
    let first_divergence = match (stock_finish, candidate_finish) {
        (Ok(()), Ok(())) => None,
        (stock_result, candidate_result) => Some(divergence(
            script.len(),
            stock,
            candidate,
            "finish",
            format!("stock {stock_result:?}, candidate {candidate_result:?}"),
        )),
    };
    ComparisonReport {
        stock: stock.profile().clone(),
        candidate: candidate.profile().clone(),
        steps: script.len(),
        scope,
        first_divergence,
    }
}

const fn comparison_scope(stock: &RadioBackend, candidate: &RadioBackend) -> ComparisonScope {
    match (stock, candidate) {
        (RadioBackend::Modeled(_), RadioBackend::Modeled(_)) => ComparisonScope::Modeled,
        (RadioBackend::Recorded { .. }, RadioBackend::Recorded { .. }) => ComparisonScope::Recorded,
        _ => ComparisonScope::Mixed,
    }
}

fn divergence(
    step: usize,
    stock: &VirtualRadio,
    candidate: &VirtualRadio,
    field: &str,
    detail: impl std::fmt::Display,
) -> Divergence {
    let stock_tick = stock.now();
    let candidate_tick = candidate.now();
    Divergence {
        step,
        tick: stock_tick,
        candidate_tick,
        field: field.to_owned(),
        detail: format!(
            "{field} differs at stock tick {stock_tick} and candidate tick {candidate_tick}: {detail}"
        ),
    }
}

fn compare_state(
    stock: &RadioState,
    candidate: &RadioState,
    scope: ComparisonScope,
) -> Option<(&'static str, String)> {
    if stock.clock != candidate.clock {
        return Some((
            "clock",
            format!(
                "stock tick {}, candidate tick {}",
                stock.clock.now(),
                candidate.clock.now()
            ),
        ));
    }
    let stock_queue = &stock.queue;
    let candidate_queue = &candidate.queue;
    if stock_queue != candidate_queue {
        return Some((
            "queue",
            format!("stock queue {stock_queue:?}, candidate queue {candidate_queue:?}"),
        ));
    }
    let stock_trace = &stock.trace;
    let candidate_trace = &candidate.trace;
    if stock_trace != candidate_trace {
        return Some((
            "trace",
            format!("stock trace {stock_trace:?}, candidate trace {candidate_trace:?}"),
        ));
    }
    let stock_next = stock.next_sequence;
    let candidate_next = candidate.next_sequence;
    if stock_next != candidate_next {
        return Some((
            "sequence",
            format!("stock next sequence {stock_next}, candidate next sequence {candidate_next}"),
        ));
    }
    match scope {
        ComparisonScope::Modeled => {
            if let (RadioBackend::Modeled(stock_server), RadioBackend::Modeled(candidate_server)) =
                (&stock.backend, &candidate.backend)
                && stock_server != candidate_server
            {
                return Some((
                    "backend",
                    format!(
                        "stock backend {stock_server:?}, candidate backend {candidate_server:?}"
                    ),
                ));
            }
        }
        ComparisonScope::Recorded => {
            if let (
                RadioBackend::Recorded {
                    responder: stock_responder,
                    sd: stock_sd,
                },
                RadioBackend::Recorded {
                    responder: candidate_responder,
                    sd: candidate_sd,
                },
            ) = (&stock.backend, &candidate.backend)
            {
                if stock_responder.cursor() != candidate_responder.cursor() {
                    return Some((
                        "backend.cursor",
                        format!(
                            "stock cursor {}, candidate cursor {}",
                            stock_responder.cursor(),
                            candidate_responder.cursor()
                        ),
                    ));
                }
                if stock_sd != candidate_sd {
                    return Some((
                        "backend.sd",
                        format!("stock SD {stock_sd:?}, candidate SD {candidate_sd:?}"),
                    ));
                }
            }
        }
        ComparisonScope::Mixed => {}
    }
    None
}

fn run_step(radio: &mut VirtualRadio, step: &ScriptStep) -> StepOutcome {
    match step {
        ScriptStep::Tick => match radio.tick() {
            Ok(()) => StepOutcome::Unit,
            Err(error) => StepOutcome::Error(error.to_string()),
        },
        ScriptStep::Advance(ticks) => match radio.advance(*ticks) {
            Ok(()) => StepOutcome::Unit,
            Err(error) => StepOutcome::Error(error.to_string()),
        },
        ScriptStep::SendLine(line) => match radio.send_line(line) {
            Ok(lines) => StepOutcome::Lines(lines),
            Err(error) => StepOutcome::Error(error.to_string()),
        },
        ScriptStep::SendBytes(bytes) => match radio.send_bytes(bytes) {
            Ok(response) => StepOutcome::Bytes(response),
            Err(error) => StepOutcome::Error(error.to_string()),
        },
        ScriptStep::Schedule { at, event } => match radio.schedule(*at, event.clone()) {
            Ok(sequence) => StepOutcome::Sequence(sequence),
            Err(error) => StepOutcome::Error(error.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SerialExchange;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn profile(mode: FirmwareMode) -> RadioProfile {
        RadioProfile {
            firmware: Identity {
                label: "fw".into(),
                digest: Sha256Digest::from_bytes([1; 32]),
            },
            media: Identity {
                label: "sd".into(),
                digest: Sha256Digest::from_bytes([2; 32]),
            },
            mode,
        }
    }

    fn capture(exchanges: &[(&[u8], &[u8])]) -> Result<CaptureLog> {
        let mut log = CaptureLog::new();
        for &(request, response) in exchanges {
            log.push(SerialExchange::new(None, request, response)?)?;
        }
        Ok(log)
    }

    #[test]
    fn modeled_serial_and_sd_commands() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let ping = radio.send_line("cpuping p")?;
        assert_eq!(
            ping.first().map(String::as_str),
            Some("cpuping_r OK,P,V1.02.000"),
            "cpuping reply"
        );
        let _write = radio.send_line("memw p 1000 32 12345678")?;
        let read = radio.send_line("memr p 1000 32 1")?;
        assert_eq!(
            read.first().map(String::as_str),
            Some("memr_r OK,P,00001000,12345678"),
            "memr reply"
        );
        let _sdwrite = radio.send_line("sdwrite p 1 2")?;
        let sdread = radio.send_line("sdread p 1")?;
        assert_eq!(
            sdread.first().map(String::as_str),
            Some("sdread_r OK,P,data-2"),
            "sdread reply"
        );
        assert_eq!(
            radio.sd().files().first().map(String::as_str),
            Some("data-2"),
            "SD slot updated"
        );
        let _mount = radio.send_line("sdmnt p")?;
        assert!(radio.sd().mounted(), "SD card mounted");
        let _unmount = radio.send_line("sdnmnt p")?;
        assert!(!radio.sd().mounted(), "SD card unmounted");
        assert!(!radio.trace().is_empty(), "trace recorded exchanges");
        radio.finish()?;
        Ok(())
    }

    #[test]
    fn recorded_peer_replay_and_finish() -> TestResult {
        let log = capture(&[
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
            (
                b"sdread p 1".as_slice(),
                b"sdread_r OK,P,data-1\r\n".as_slice(),
            ),
        ])?;
        let mut radio = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let ping = radio.send_line("cpuping p")?;
        assert_eq!(
            ping.first().map(String::as_str),
            Some("cpuping_r OK,P,V1.02.000"),
            "recorded ping"
        );
        assert!(
            matches!(radio.finish(), Err(EmuError::InvalidCapture { .. })),
            "unconsumed exchange reported"
        );
        let sd = radio.send_line("sdread p 1")?;
        assert_eq!(
            sd.first().map(String::as_str),
            Some("sdread_r OK,P,data-1"),
            "recorded SD read"
        );
        radio.finish()?;
        assert!(
            matches!(
                radio.send_line("extra"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "extra request reported"
        );
        Ok(())
    }

    #[test]
    fn clock_schedules_same_time_events_and_bounds_queue() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let first = radio.schedule(2, EventKind::Note("first".to_owned()))?;
        let second = radio.schedule(2, EventKind::Note("second".to_owned()))?;
        let _serial = radio.schedule(2, EventKind::SerialLine("cpuping p".to_owned()))?;
        assert!(first < second, "same-time events keep scheduling order");
        assert_eq!(radio.pending_events().len(), 3, "three pending events");
        radio.advance(2)?;
        assert!(radio.pending_events().is_empty(), "due events drained");
        let notes: Vec<&str> = radio
            .trace()
            .iter()
            .filter_map(|entry| match entry.kind() {
                TraceKind::Event(EventKind::Note(note)) => Some(note.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notes, vec!["first", "second"], "same-time note order");
        assert!(
            matches!(
                radio.schedule(1, EventKind::Note("past".to_owned())),
                Err(EmuError::InvalidPlan { .. })
            ),
            "past event rejected"
        );
        for index in 0..MAX_SCHEDULED_EVENTS {
            let _sequence = radio.schedule(10, EventKind::Note(format!("n{index}")))?;
        }
        assert!(
            matches!(
                radio.schedule(10, EventKind::Note("overflow".to_owned())),
                Err(EmuError::InvalidPlan { .. })
            ),
            "full queue rejected"
        );
        Ok(())
    }

    #[test]
    fn bounded_trace_retains_newest_entries() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let rounds = MAX_TRACE_ENTRIES
            .div_ceil(MAX_SCHEDULED_EVENTS)
            .saturating_add(1);
        for round in 0..rounds {
            for index in 0..MAX_SCHEDULED_EVENTS {
                let _sequence = radio.schedule(
                    radio.now() + 1,
                    EventKind::Note(format!("r{round}n{index}")),
                )?;
            }
            radio.tick()?;
        }
        assert_eq!(radio.trace().len(), MAX_TRACE_ENTRIES, "trace bounded");
        let last = radio.trace().last().ok_or("missing last trace entry")?;
        let last_round = rounds.saturating_sub(1);
        let last_index = MAX_SCHEDULED_EVENTS.saturating_sub(1);
        let expected = EventKind::Note(format!("r{last_round}n{last_index}"));
        assert_eq!(
            last.kind(),
            &TraceKind::Event(expected),
            "newest trace entry retained"
        );
        Ok(())
    }

    #[test]
    fn scheduled_serial_and_sd_events() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let _mount = radio.schedule(1, EventKind::SdMount)?;
        let _unmount = radio.schedule(2, EventKind::SdUnmount)?;
        let _serial = radio.schedule(3, EventKind::SerialLine("sdread p 1".to_owned()))?;
        radio.tick()?;
        assert!(radio.sd().mounted(), "mounted at tick 1");
        radio.tick()?;
        assert!(!radio.sd().mounted(), "unmounted at tick 2");
        radio.tick()?;
        let serial = radio
            .trace()
            .iter()
            .rev()
            .find_map(|entry| match entry.kind() {
                TraceKind::Serial { response_hex, .. } => Some(response_hex.as_str()),
                _ => None,
            })
            .ok_or("missing serial trace")?;
        assert!(!serial.is_empty(), "serial response recorded");
        Ok(())
    }

    #[test]
    fn checkpoint_restore_fork_discard_and_profile_binding() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let _write = radio.send_line("memw p 1000 32 12345678")?;
        let _sdwrite = radio.send_line("sdwrite p 1 2")?;
        let checkpoint = radio.checkpoint();
        let _write = radio.send_line("memw p 1000 32 87654321")?;
        let _sdwrite = radio.send_line("sdwrite p 1 3")?;
        let _note = radio.schedule(5, EventKind::Note("pending".to_owned()))?;
        let mut branch = radio.fork();
        let _branch_write = branch.send_line("memw p 1000 32 11111111")?;
        let branch_read = branch.send_line("memr p 1000 32 1")?;
        assert_eq!(
            branch_read.first().map(String::as_str),
            Some("memr_r OK,P,00001000,11111111"),
            "branch memory changed"
        );
        let original_read = radio.send_line("memr p 1000 32 1")?;
        assert_eq!(
            original_read.first().map(String::as_str),
            Some("memr_r OK,P,00001000,87654321"),
            "fork shares sparse storage copy-on-write"
        );
        branch.discard();
        radio.restore(&checkpoint)?;
        assert_eq!(radio.now(), 0, "clock restored");
        assert!(radio.pending_events().is_empty(), "queue restored");
        let restored_read = radio.send_line("memr p 1000 32 1")?;
        assert_eq!(
            restored_read.first().map(String::as_str),
            Some("memr_r OK,P,00001000,12345678"),
            "memory restored"
        );
        let restored_sd = radio.send_line("sdread p 1")?;
        assert_eq!(
            restored_sd.first().map(String::as_str),
            Some("sdread_r OK,P,data-2"),
            "SD restored"
        );
        let mut other = VirtualRadio::modeled(RadioProfile::new(
            Identity::new("fw", Sha256Digest::from_bytes([1; 32]))?,
            Identity::new("sd", Sha256Digest::from_bytes([3; 32]))?,
            FirmwareMode::V102,
        )?)?;
        assert!(
            matches!(
                other.restore(&checkpoint),
                Err(EmuError::InvalidPlan { .. })
            ),
            "media identity mismatch rejected"
        );
        let mut firmware_other = VirtualRadio::modeled(RadioProfile::new(
            Identity::new("fw", Sha256Digest::from_bytes([3; 32]))?,
            Identity::new("sd", Sha256Digest::from_bytes([2; 32]))?,
            FirmwareMode::V102,
        )?)?;
        assert!(
            matches!(
                firmware_other.restore(&checkpoint),
                Err(EmuError::InvalidPlan { .. })
            ),
            "firmware identity mismatch rejected"
        );
        Ok(())
    }

    #[test]
    fn checkpoint_json_round_trip_preserves_devices_and_cursor() -> TestResult {
        let log = capture(&[(
            b"cpuping p".as_slice(),
            b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
        )])?;
        let mut radio = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let _ping = radio.send_line("cpuping p")?;
        let _note = radio.schedule(4, EventKind::Note("later".to_owned()))?;
        let checkpoint = radio.checkpoint();
        let json = checkpoint.to_json()?;
        let parsed = RadioCheckpoint::from_json(&json)?;
        assert_eq!(parsed, checkpoint, "checkpoint JSON round trip");
        assert_eq!(
            parsed.backend().responder().map(ReplayResponder::cursor),
            Some(1),
            "replay cursor preserved"
        );
        assert_eq!(parsed.pending_events().len(), 1, "queue preserved");
        assert_eq!(parsed.now(), 0, "clock preserved");
        let mut resumed = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        resumed.restore(&parsed)?;
        assert_eq!(resumed.now(), 0, "resumed clock");
        assert_eq!(resumed.pending_events().len(), 1, "resumed queue");
        resumed.finish()?;
        Ok(())
    }

    #[test]
    fn profile_roundtrip_and_unsupported_mode() -> TestResult {
        let base = profile(FirmwareMode::V103);
        let json = base.to_json()?;
        let parsed = RadioProfile::from_json(&json)?;
        assert_eq!(parsed, base, "profile JSON round trip");
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("profile.json");
        base.write_to_file(&path)?;
        let from_file = RadioProfile::read_from_file(&path)?;
        assert_eq!(from_file, base, "profile file round trip");
        assert!(base.write_to_file(&path).is_err(), "no profile clobber");
        let unsupported = profile(FirmwareMode::Unsupported);
        assert!(
            matches!(
                VirtualRadio::modeled(unsupported),
                Err(EmuError::Unsupported { .. })
            ),
            "unsupported firmware mode rejected"
        );
        Ok(())
    }

    #[test]
    fn advance_records_due_time_and_invalid_restore_preserves_state() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let _seq = radio.schedule(2, EventKind::Note("marker".to_owned()))?;
        radio.advance(5)?;
        assert_eq!(radio.now(), 5, "final clock");
        assert_eq!(
            radio.trace().first().ok_or("missing marker")?.tick(),
            2,
            "marker time"
        );
        let original = radio.checkpoint();
        let mut invalid = original.clone();
        invalid.version = 9;
        assert!(
            radio.restore(&invalid).is_err(),
            "unknown checkpoint version"
        );
        assert_eq!(
            radio.checkpoint(),
            original,
            "failed restore preserves state"
        );
        Ok(())
    }

    #[test]
    fn comparison_rejects_matching_errors_and_unconsumed_exchanges() -> TestResult {
        let log = capture(&[(b"ping", b"pong")])?;
        let mut stock = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let mut candidate = stock.fork();
        let partial = compare_scripted(&mut stock, &mut candidate, &[ScriptStep::Tick]);
        assert!(!partial.matches(), "unconsumed exchange");
        let failed = compare_scripted(
            &mut stock,
            &mut candidate,
            &[ScriptStep::SendBytes(b"other".to_vec())],
        );
        assert_eq!(
            failed.first_divergence().ok_or("missing error")?.step(),
            0,
            "identical errors fail immediately"
        );
        Ok(())
    }

    #[test]
    fn compare_scripted_reports_first_divergence() -> TestResult {
        let log = capture(&[
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
            (
                b"sdread p 1".as_slice(),
                b"sdread_r OK,P,other\r\n".as_slice(),
            ),
        ])?;
        let mut stock = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut candidate = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let script = [
            ScriptStep::SendLine("cpuping p".to_owned()),
            ScriptStep::SendLine("sdread p 1".to_owned()),
        ];
        let report = compare_scripted(&mut stock, &mut candidate, &script);
        assert!(!report.matches(), "candidate diverges");
        let divergence = report.first_divergence().ok_or("missing divergence")?;
        assert_eq!(divergence.step(), 1, "first divergence step");
        assert_eq!(report.steps(), 2, "steps executed");
        let mut matching_stock = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut matching_candidate = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let report = compare_scripted(&mut matching_stock, &mut matching_candidate, &script);
        assert!(report.matches(), "identical radios match");
        Ok(())
    }

    #[test]
    fn unchanged_fork_matches_original_after_tick_and_scheduling() -> TestResult {
        let mut original = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut fork = original.fork();
        let script = [
            ScriptStep::Tick,
            ScriptStep::Schedule {
                at: 2,
                event: EventKind::Note("same".to_owned()),
            },
            ScriptStep::Advance(2),
        ];
        let report = compare_scripted(&mut original, &mut fork, &script);
        assert!(
            report.matches(),
            "fork matches original: {:?}",
            report.first_divergence()
        );
        assert_eq!(report.scope(), ComparisonScope::Modeled, "modeled scope");
        assert!(
            report.scope().compares_device_state(),
            "device state compared"
        );
        Ok(())
    }

    #[test]
    fn restore_matches_original_at_checkpoint() -> TestResult {
        let mut original = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let _write = original.send_line("memw p 1000 32 12345678")?;
        let checkpoint = original.checkpoint();
        let mut restored = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        restored.restore(&checkpoint)?;
        let script = [
            ScriptStep::SendLine("memr p 1000 32 1".to_owned()),
            ScriptStep::Tick,
        ];
        let report = compare_scripted(&mut original, &mut restored, &script);
        assert!(
            report.matches(),
            "restore matches original: {:?}",
            report.first_divergence()
        );
        Ok(())
    }

    #[test]
    fn trace_rollover_matches_after_fork() -> TestResult {
        let mut original = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut fork = original.fork();
        let script =
            vec![ScriptStep::SendLine("cpuping p".to_owned()); MAX_TRACE_ENTRIES.saturating_add(5)];
        let report = compare_scripted(&mut original, &mut fork, &script);
        assert!(
            report.matches(),
            "trace rollover matches: {:?}",
            report.first_divergence()
        );
        assert_eq!(
            original.trace().len(),
            MAX_TRACE_ENTRIES,
            "original trace bounded"
        );
        assert_eq!(fork.trace().len(), MAX_TRACE_ENTRIES, "fork trace bounded");
        Ok(())
    }

    #[test]
    fn recorded_comparison_reports_changed_response_at_step_two() -> TestResult {
        let stock_log = capture(&[
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
            (
                b"sdread p 1".as_slice(),
                b"sdread_r OK,P,data-1\r\n".as_slice(),
            ),
        ])?;
        let candidate_log = capture(&[
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
            (
                b"sdread p 1".as_slice(),
                b"sdread_r OK,P,data-2\r\n".as_slice(),
            ),
        ])?;
        let mut stock = VirtualRadio::recorded(profile(FirmwareMode::V102), &stock_log)?;
        let mut candidate = VirtualRadio::recorded(profile(FirmwareMode::V102), &candidate_log)?;
        let script = [
            ScriptStep::SendLine("cpuping p".to_owned()),
            ScriptStep::SendLine("sdread p 1".to_owned()),
        ];
        let report = compare_scripted(&mut stock, &mut candidate, &script);
        let divergence = report.first_divergence().ok_or("missing divergence")?;
        assert_eq!(divergence.step(), 1, "first divergence at second step");
        assert_eq!(divergence.field(), "outcome", "outcome field");
        assert_eq!(divergence.tick(), 0, "stock tick");
        assert_eq!(divergence.candidate_tick(), 0, "candidate tick");
        assert_eq!(report.scope(), ComparisonScope::Recorded, "recorded scope");
        Ok(())
    }

    #[test]
    fn comparison_reports_state_field_and_both_ticks() -> TestResult {
        let mut stock = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut candidate = stock.fork();
        let _write = candidate.send_line("memw p 1000 32 12345678")?;
        let report = compare_scripted(&mut stock, &mut candidate, &[ScriptStep::Tick]);
        let divergence = report.first_divergence().ok_or("missing divergence")?;
        assert_eq!(divergence.field(), "trace", "trace field differs");
        assert_eq!(divergence.tick(), 1, "stock tick");
        assert_eq!(divergence.candidate_tick(), 1, "candidate tick");
        assert!(
            divergence.detail().contains("stock tick 1"),
            "detail names stock tick"
        );
        assert!(
            divergence.detail().contains("candidate tick 1"),
            "detail names candidate tick"
        );
        Ok(())
    }

    #[test]
    fn cross_backend_match_reports_unobserved_device_state() -> TestResult {
        let log = capture(&[(
            b"sdwrite p 1 2".as_slice(),
            b"sdwrite_r OK,P\r\n".as_slice(),
        )])?;
        let mut stock = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let mut candidate = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let script = [ScriptStep::SendLine("sdwrite p 1 2".to_owned())];
        let report = compare_scripted(&mut stock, &mut candidate, &script);
        assert!(report.matches(), "mixed backends match observable outcomes");
        assert_eq!(report.scope(), ComparisonScope::Mixed, "mixed scope");
        assert!(
            !report.scope().compares_device_state(),
            "device state unobserved"
        );
        assert_eq!(
            stock.sd().files().first().map(String::as_str),
            Some("data-2"),
            "modeled SD updated"
        );
        assert_eq!(
            candidate.sd().files().first().map(String::as_str),
            Some("0123456789abcdefghijklmnopqrstuvwxyz!\"#$"),
            "recorded SD unchanged"
        );
        Ok(())
    }

    #[test]
    fn failed_scheduled_line_preserves_recording_and_queue() -> TestResult {
        let invalid = [0xff_u8, 0xfe];
        let log = capture(&[
            (b"cpuping p".as_slice(), invalid.as_slice()),
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
        ])?;
        let mut radio = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let _sequence = radio.schedule(1, EventKind::SerialLine("cpuping p".to_owned()))?;
        assert!(
            matches!(radio.tick(), Err(EmuError::InvalidCapture { .. })),
            "first tick fails"
        );
        assert_eq!(
            radio.backend().responder().map(ReplayResponder::cursor),
            Some(0),
            "cursor unchanged after failure"
        );
        assert_eq!(radio.pending_events().len(), 1, "event remains pending");
        assert_eq!(radio.now(), 1, "clock stops at failed event tick");
        let failed = radio.trace().last().ok_or("missing failure trace")?;
        assert!(
            matches!(failed.kind(), TraceKind::EventFailed { .. }),
            "failure trace recorded"
        );
        assert!(
            matches!(radio.finish(), Err(EmuError::InvalidCapture { .. })),
            "recording still unconsumed"
        );
        assert!(
            matches!(radio.advance(0), Err(EmuError::InvalidCapture { .. })),
            "retry fails on the same first reply"
        );
        assert_eq!(
            radio.backend().responder().map(ReplayResponder::cursor),
            Some(0),
            "cursor still unchanged"
        );
        assert_eq!(
            radio.pending_events().len(),
            1,
            "event still pending after retry"
        );
        assert_eq!(radio.now(), 1, "clock still at failed event tick");
        let failures = radio
            .trace()
            .iter()
            .filter(|entry| matches!(entry.kind(), TraceKind::EventFailed { .. }))
            .count();
        assert_eq!(failures, 2, "two failure traces recorded");
        assert!(
            matches!(radio.finish(), Err(EmuError::InvalidCapture { .. })),
            "recording still unconsumed after retry"
        );
        Ok(())
    }

    #[test]
    fn raw_bytes_recorded_arbitrary_and_line_decode_failure_preserves_cursor() -> TestResult {
        let request = [0x00_u8, 0xff];
        let response = [0xfe_u8, 0x01];
        let raw_log = capture(&[(request.as_slice(), response.as_slice())])?;
        let mut raw_radio = VirtualRadio::recorded(profile(FirmwareMode::V102), &raw_log)?;
        assert_eq!(
            raw_radio.send_bytes(&request)?.as_slice(),
            response.as_slice(),
            "arbitrary request bytes matched"
        );
        raw_radio.finish()?;

        let invalid_response = [0xfe_u8, 0x01];
        let log = capture(&[(b"ping".as_slice(), invalid_response.as_slice())])?;
        let mut radio = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        assert!(
            matches!(
                radio.send_line("ping"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "line decode failure"
        );
        assert_eq!(
            radio.backend().responder().map(ReplayResponder::cursor),
            Some(0),
            "cursor unchanged after line decode failure"
        );
        assert_eq!(
            radio.send_bytes(b"ping")?.as_slice(),
            invalid_response.as_slice(),
            "raw bytes still available after line failure"
        );
        radio.finish()?;
        Ok(())
    }

    #[test]
    fn checkpoint_serde_validates_version_and_round_trips() -> TestResult {
        let radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let checkpoint = radio.checkpoint();
        let mut value = serde_json::to_value(&checkpoint)?;
        let object = value.as_object_mut().ok_or("checkpoint object")?;
        let _previous = object.insert("version".to_owned(), serde_json::Value::from(9));
        assert!(
            serde_json::from_value::<RadioCheckpoint>(value).is_err(),
            "direct serde rejects unknown version"
        );
        let mut invalid = checkpoint;
        invalid.version = 9;
        assert!(
            serde_json::to_string(&invalid).is_err(),
            "serialization validates version"
        );
        Ok(())
    }

    #[test]
    fn a_stored_trace_holds_hexadecimal_text() -> TestResult {
        let entry = TraceKind::Serial {
            request_hex: hex::encode(b"ping"),
            response_hex: hex::encode(b"pong"),
            skipped: 0,
        };
        let stored = serde_json::to_value(&entry)?;
        let read: TraceKind = serde_json::from_value(stored.clone())?;
        assert_eq!(read, entry, "a stored entry reads back");
        for field in ["/Serial/request_hex", "/Serial/response_hex"] {
            let mut changed = stored.clone();
            *changed.pointer_mut(field).ok_or("field")? = "7".into();
            assert!(
                serde_json::from_value::<TraceKind>(changed).is_err(),
                "{field} with half a byte"
            );
        }
        Ok(())
    }

    #[test]
    fn identity_and_profile_serde_validate_labels_and_mode() -> TestResult {
        let valid = profile(FirmwareMode::V102);
        let valid_json = serde_json::to_string(&valid)?;
        let parsed = RadioProfile::from_json(&valid_json)?;
        assert_eq!(parsed, valid, "valid profile round trip");
        let digest = Sha256Digest::from_bytes([1; 32]);
        assert!(
            matches!(
                Identity::new("   ", digest),
                Err(EmuError::InvalidPlan { .. })
            ),
            "blank identity rejected at construction"
        );
        assert!(
            matches!(
                Identity::new("x".repeat(MAX_LINE_BYTES + 1), digest),
                Err(EmuError::InvalidPlan { .. })
            ),
            "oversized label rejected at construction"
        );
        let blank = Identity {
            label: "   ".into(),
            digest,
        };
        assert!(
            serde_json::to_string(&blank).is_err(),
            "blank identity serialization rejected"
        );
        let blank_json = serde_json::json!({
            "label": "",
            "digest": "01".repeat(32),
        });
        assert!(
            serde_json::from_value::<Identity>(blank_json).is_err(),
            "blank identity decode rejected"
        );
        let profile_json = serde_json::json!({
            "firmware": {"label": "", "digest": "01".repeat(32)},
            "media": {"label": "sd", "digest": "02".repeat(32)},
            "mode": "V102",
        });
        assert!(
            serde_json::from_value::<RadioProfile>(profile_json).is_err(),
            "blank profile identity decode rejected"
        );
        let unsupported = profile(FirmwareMode::Unsupported);
        assert!(
            serde_json::to_string(&unsupported).is_err(),
            "unsupported mode serialization rejected"
        );
        let unsupported_json = serde_json::json!({
            "firmware": {"label": "fw", "digest": "01".repeat(32)},
            "media": {"label": "sd", "digest": "02".repeat(32)},
            "mode": "Unsupported",
        });
        assert!(
            serde_json::from_value::<RadioProfile>(unsupported_json).is_err(),
            "unsupported mode decode rejected"
        );
        Ok(())
    }

    #[test]
    fn replay_responder_serde_validates_cursor_and_skips() -> TestResult {
        let valid = serde_json::json!({
            "exchanges": [{"request": [112, 105, 110, 103], "response": [112, 111, 110, 103]}],
            "cursor": 1,
            "mode": "Strict",
            "last_skipped": 0,
        });
        let responder: ReplayResponder = serde_json::from_value(valid)?;
        assert!(responder.is_complete(), "valid complete responder");
        responder.finish()?;
        let bad_cursor = serde_json::json!({
            "exchanges": [{"request": [112], "response": [112]}],
            "cursor": 2,
            "mode": "Strict",
            "last_skipped": 0,
        });
        assert!(
            serde_json::from_value::<ReplayResponder>(bad_cursor).is_err(),
            "cursor beyond recording rejected"
        );
        let bad_skip = serde_json::json!({
            "exchanges": [{"request": [112], "response": [112]}],
            "cursor": 1,
            "mode": "Strict",
            "last_skipped": 1,
        });
        assert!(
            serde_json::from_value::<ReplayResponder>(bad_skip).is_err(),
            "strict skipped count rejected"
        );
        let search_skip = serde_json::json!({
            "exchanges": [{"request": [112], "response": [112]}],
            "cursor": 1,
            "mode": "Search",
            "last_skipped": 1,
        });
        let responder: ReplayResponder = serde_json::from_value(search_skip)?;
        assert_eq!(responder.last_skipped(), 1, "search skipped count accepted");
        responder.finish()?;
        Ok(())
    }

    #[test]
    fn accepted_checkpoint_round_trips_after_restore_at_sequence_boundary() -> TestResult {
        let mut source = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let _ping = source.send_line("cpuping p")?;
        for next in [u64::MAX - 1, u64::MAX] {
            let mut checkpoint = source.checkpoint();
            checkpoint.state.next_sequence = next;
            let loaded = RadioCheckpoint::from_json(&checkpoint.to_json()?)?;
            let mut restored = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
            restored.restore(&loaded)?;
            let after = restored.checkpoint();
            assert_eq!(after, loaded, "restoring preserves every sequence");
            assert_eq!(
                RadioCheckpoint::from_json(&after.to_json()?)?,
                loaded,
                "restored state remains serializable"
            );
            assert_eq!(
                restored.fork().checkpoint(),
                loaded,
                "fork has no observable effect"
            );
            if next == u64::MAX {
                let result = restored.send_line("cpuping p");
                assert!(
                    matches!(result, Err(EmuError::InvalidPlan { .. })),
                    "sequence exhausted: {result:?}"
                );
                assert_eq!(
                    restored.checkpoint(),
                    loaded,
                    "failed exchange preserves state"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn many_small_forks_share_recording_and_keep_distinct_cursors() -> TestResult {
        let log = capture(&[
            (
                b"cpuping p".as_slice(),
                b"cpuping_r OK,P,V1.02.000\r\n".as_slice(),
            ),
            (
                b"sdread p 1".as_slice(),
                b"sdread_r OK,P,data-1\r\n".as_slice(),
            ),
        ])?;
        let mut original = VirtualRadio::recorded(profile(FirmwareMode::V102), &log)?;
        let mut forks = Vec::new();
        for _ in 0..64 {
            forks.push(original.fork());
        }
        let original_responder = original.backend().responder().ok_or("missing responder")?;
        for fork in &forks {
            let responder = fork.backend().responder().ok_or("missing fork responder")?;
            assert!(
                original_responder.shares_recording(responder),
                "fork shares recording bytes"
            );
        }
        let first = forks.first_mut().ok_or("missing first fork")?;
        let _ping = first.send_line("cpuping p")?;
        assert_eq!(
            first.backend().responder().map(ReplayResponder::cursor),
            Some(1),
            "first fork cursor advanced"
        );
        assert_eq!(
            original.backend().responder().map(ReplayResponder::cursor),
            Some(0),
            "original cursor unchanged"
        );
        let second = forks.get(1).ok_or("missing second fork")?;
        assert_eq!(
            second.backend().responder().map(ReplayResponder::cursor),
            Some(0),
            "second fork cursor unchanged"
        );
        for fork in &mut forks {
            drop(fork.finish());
        }
        let _ping = original.send_line("cpuping p")?;
        let _sd = original.send_line("sdread p 1")?;
        original.finish()?;
        Ok(())
    }

    #[test]
    fn serial_line_and_event_payload_bounds() -> TestResult {
        let mut radio = VirtualRadio::modeled(profile(FirmwareMode::V102))?;
        let long_line = "a".repeat(MAX_LINE_BYTES + 1);
        assert!(
            matches!(
                radio.send_line(&long_line),
                Err(EmuError::InvalidCapture { .. })
            ),
            "long serial line rejected"
        );
        assert!(
            matches!(
                radio.send_bytes(long_line.as_bytes()),
                Err(EmuError::InvalidCapture { .. })
            ),
            "long raw request rejected"
        );
        let long_event = EventKind::Note("a".repeat(MAX_EVENT_TEXT_BYTES + 1));
        assert!(
            matches!(
                radio.schedule(1, long_event),
                Err(EmuError::InvalidCapture { .. })
            ),
            "long event payload rejected"
        );
        assert!(
            radio.trace().is_empty(),
            "rejected requests record no trace"
        );
        assert!(
            radio.pending_events().is_empty(),
            "rejected event not queued"
        );
        Ok(())
    }
}
