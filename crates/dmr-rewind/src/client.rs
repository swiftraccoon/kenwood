// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The client, its settings, its events and its errors.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, SystemTime};

use dmr_rewind_core::{
    DmrAudioSubtype, FullLinkControl, MAX_DATAGRAM_LEN, MAX_PAYLOAD_LEN, Packet, PacketFlags,
    PacketType, Payload, ServiceCode, Subscription as WireSubscription, TransportSequence,
    VersionData, authentication_digest,
};
use tokio::net::UdpSocket;
use tokio::time::{Instant, timeout_at};

use crate::config::{ConfigError, DestinationId, SubscriberId, SubscriptionKind};

/// Default of [`ClientConfig::with_timeout`], 15 s.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// Default of [`ClientConfig::with_keepalive_interval`], 5 s.
pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// Default of [`ClientConfig::with_send_timeout`], 5 s.
pub const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Most events that the client keeps while it logs in and subscribes.
///
/// It returns them afterwards. One more is [`Error::PendingQueueOverflow`].
pub const MAX_PENDING_EVENTS: usize = 1_024;
/// Most bytes that the datagrams of these events have together, 4 MiB.
pub const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
const MAX_DESCRIPTION_LEN: usize = MAX_PAYLOAD_LEN - 5;

/// Calls to receive: those to a talkgroup or the private calls to a DMR ID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Subscription {
    kind: SubscriptionKind,
    destination_id: DestinationId,
}

impl Subscription {
    /// The calls to a talkgroup.
    #[must_use]
    pub const fn group(destination_id: DestinationId) -> Self {
        Self {
            kind: SubscriptionKind::Group,
            destination_id,
        }
    }

    /// The private calls to a DMR ID.
    #[must_use]
    pub const fn private(destination_id: DestinationId) -> Self {
        Self {
            kind: SubscriptionKind::Private,
            destination_id,
        }
    }

    /// The calls of a kind to a destination.
    #[must_use]
    pub const fn new(kind: SubscriptionKind, destination_id: DestinationId) -> Self {
        Self {
            kind,
            destination_id,
        }
    }

    /// Return whether it is about group or private calls.
    #[must_use]
    pub const fn kind(self) -> SubscriptionKind {
        self.kind
    }

    /// Return the talkgroup or the called DMR ID.
    #[must_use]
    pub const fn destination_id(self) -> DestinationId {
        self.destination_id
    }
}

/// Where and how a [`Client`] logs in.
///
/// | Setting | Default |
/// | --- | --- |
/// | [`with_subscriptions`](Self::with_subscriptions) | none |
/// | [`with_timeout`](Self::with_timeout) | 15 s |
/// | [`with_keepalive_interval`](Self::with_keepalive_interval) | 5 s |
/// | [`with_send_timeout`](Self::with_send_timeout) | 5 s |
/// | [`with_bind`](Self::with_bind) | any local address and port |
/// | [`with_description`](Self::with_description) | `dmr-rewind/` and its version |
///
/// Each of them returns a [`ConfigError`] for a value that does not fit the
/// others. The `Debug` output has no password.
///
/// ```
/// use std::time::Duration;
///
/// use dmr_rewind::{ClientConfig, SubscriberId};
///
/// let server = ([203, 0, 113, 10], 54006).into();
/// let dmr_id = SubscriberId::new(1_234_567)?;
/// let config = ClientConfig::new(server, dmr_id, "example".to_owned())?
///     .with_timeout(Duration::from_secs(30))?;
/// assert_eq!(config.keepalive_interval(), Duration::from_secs(5));
/// assert!(!format!("{config:?}").contains("example"));
/// # Ok::<(), dmr_rewind::ConfigError>(())
/// ```
#[derive(Clone)]
pub struct ClientConfig {
    server: SocketAddr,
    bind: SocketAddr,
    dmr_id: SubscriberId,
    password: String,
    description: String,
    subscriptions: Vec<Subscription>,
    timeout: Duration,
    keepalive_interval: Duration,
    send_timeout: Duration,
}

impl ClientConfig {
    /// Start with the defaults.
    ///
    /// `password` is the Hotspot Security password that the user of `dmr_id`
    /// has set at `BrandMeister`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::ZeroServerPort`] or [`ConfigError::EmptyPassword`].
    pub fn new(
        server: SocketAddr,
        dmr_id: SubscriberId,
        password: String,
    ) -> Result<Self, ConfigError> {
        let bind_ip = match server.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        let config = Self {
            server,
            bind: SocketAddr::new(bind_ip, 0),
            dmr_id,
            password,
            description: format!("dmr-rewind/{}", env!("CARGO_PKG_VERSION")),
            subscriptions: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            keepalive_interval: DEFAULT_KEEPALIVE_INTERVAL,
            send_timeout: DEFAULT_SEND_TIMEOUT,
        };
        config.validate()?;
        Ok(config)
    }

    /// Set the local address of the socket.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::AddressFamily`] when one of the two addresses is
    /// IPv4 and the other one IPv6.
    pub fn with_bind(mut self, bind: SocketAddr) -> Result<Self, ConfigError> {
        self.bind = bind;
        self.validate()?;
        Ok(self)
    }

    /// Set the name with which the client introduces itself to the server.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyDescription`], or
    /// [`ConfigError::DescriptionTooLong`] above 65,484 bytes.
    pub fn with_description(mut self, description: String) -> Result<Self, ConfigError> {
        self.description = description;
        self.validate()?;
        Ok(self)
    }

    /// Set the calls to receive, in place of those set before.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::DuplicateSubscription`] when one is there twice.
    pub fn with_subscriptions(
        mut self,
        subscriptions: Vec<Subscription>,
    ) -> Result<Self, ConfigError> {
        self.subscriptions = subscriptions;
        self.validate()?;
        Ok(self)
    }

    /// Set how long the server may be silent.
    ///
    /// The time holds for each answer during the login and for the pause
    /// between two datagrams afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::TimerRelationship`] when it is not longer than the
    /// keepalive interval, or [`ConfigError::ClockRange`] when it is too long for
    /// the clock.
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, ConfigError> {
        self.timeout = timeout;
        self.validate()?;
        Ok(self)
    }

    /// Set the time between two keepalives of the client.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::TimerRelationship`] for zero and when it is not
    /// shorter than the timeout.
    pub fn with_keepalive_interval(mut self, interval: Duration) -> Result<Self, ConfigError> {
        self.keepalive_interval = interval;
        self.validate()?;
        Ok(self)
    }

    /// Set the longest time for opening the socket, for connecting it, and for
    /// each packet that the client sends.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::ZeroSendTimeout`] for zero, or
    /// [`ConfigError::ClockRange`] when it is too long for the clock.
    pub fn with_send_timeout(mut self, timeout: Duration) -> Result<Self, ConfigError> {
        self.send_timeout = timeout;
        self.validate()?;
        Ok(self)
    }

    /// Return the longest time for one step of the socket.
    #[must_use]
    pub const fn send_timeout(&self) -> Duration {
        self.send_timeout
    }

    /// Return the address of the server.
    #[must_use]
    pub const fn server(&self) -> SocketAddr {
        self.server
    }

    /// Return the local address, port 0 for any port.
    #[must_use]
    pub const fn bind(&self) -> SocketAddr {
        self.bind
    }

    /// Return the DMR ID of the user.
    #[must_use]
    pub const fn dmr_id(&self) -> SubscriberId {
        self.dmr_id
    }

    /// Return the name of the client.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Return the calls to receive.
    #[must_use]
    pub fn subscriptions(&self) -> &[Subscription] {
        &self.subscriptions
    }

    /// Return how long the server may be silent.
    #[must_use]
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Return the time between two keepalives.
    #[must_use]
    pub const fn keepalive_interval(&self) -> Duration {
        self.keepalive_interval
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.server.port() == 0 {
            return Err(ConfigError::ZeroServerPort);
        }
        if self.bind.is_ipv4() != self.server.is_ipv4() {
            return Err(ConfigError::AddressFamily);
        }
        if self.password.is_empty() {
            return Err(ConfigError::EmptyPassword);
        }
        if self.description.is_empty() {
            return Err(ConfigError::EmptyDescription);
        }
        if self.description.len() > MAX_DESCRIPTION_LEN {
            return Err(ConfigError::DescriptionTooLong {
                actual: self.description.len(),
                maximum: MAX_DESCRIPTION_LEN,
            });
        }
        if self.keepalive_interval.is_zero() || self.timeout <= self.keepalive_interval {
            return Err(ConfigError::TimerRelationship {
                timeout: self.timeout,
                keepalive: self.keepalive_interval,
            });
        }
        if self.send_timeout.is_zero() {
            return Err(ConfigError::ZeroSendTimeout);
        }
        let validation_instant = Instant::now();
        for duration in [self.timeout, self.keepalive_interval, self.send_timeout] {
            if validation_instant.checked_add(duration).is_none() {
                return Err(ConfigError::ClockRange { duration });
            }
        }

        let mut unique = HashSet::with_capacity(self.subscriptions.len());
        for subscription in &self.subscriptions {
            if !unique.insert(*subscription) {
                return Err(ConfigError::DuplicateSubscription {
                    kind: subscription.kind,
                    destination: subscription.destination_id,
                });
            }
        }
        Ok(())
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .field("server", &self.server)
            .field("bind", &self.bind)
            .field("dmr_id", &self.dmr_id)
            .field("password", &"[REDACTED]")
            .field("description", &self.description)
            .field("subscriptions", &self.subscriptions)
            .field("timeout", &self.timeout)
            .field("keepalive_interval", &self.keepalive_interval)
            .field("send_timeout", &self.send_timeout)
            .finish()
    }
}

/// Envelope, datagram and time of receipt of an [`Event`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventMetadata {
    sequence: TransportSequence,
    flags: PacketFlags,
    payload_len: u16,
    raw_datagram: Vec<u8>,
    received_at: SystemTime,
}

/// A voice header: the voice of a call starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoiceHeaderEvent {
    metadata: EventMetadata,
    link_control: FullLinkControl,
}

/// A terminator: the voice of a call ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminatorEvent {
    metadata: EventMetadata,
    link_control: Option<FullLinkControl>,
}

/// Voice of 60 ms.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioEvent {
    metadata: EventMetadata,
    subtype: DmrAudioSubtype,
    data: [u8; 27],
}

/// The embedded data of the voice, as bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmbeddedDataEvent {
    metadata: EventMetadata,
    data: Vec<u8>,
}

/// The two sides of a call with their call signs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuperHeaderEvent {
    metadata: EventMetadata,
    data: dmr_rewind_core::SuperHeader,
}

/// A report, a failure or a busy notice of the server, as bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoticeEvent {
    metadata: EventMetadata,
    data: Vec<u8>,
}

/// A packet that has no variant of its own in [`EventKind`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtherEvent {
    metadata: EventMetadata,
    packet_type: PacketType,
    payload: Payload,
}

impl EventMetadata {
    /// Return the sequence number of the packet.
    #[must_use]
    pub const fn sequence(&self) -> TransportSequence {
        self.sequence
    }

    /// Return the flags of the packet, also those without a name.
    #[must_use]
    pub const fn flags(&self) -> PacketFlags {
        self.flags
    }

    /// Return the length of the payload, in bytes.
    #[must_use]
    pub const fn payload_len(&self) -> u16 {
        self.payload_len
    }

    /// Return the datagram with its envelope, as received.
    #[must_use]
    pub fn raw_datagram(&self) -> &[u8] {
        &self.raw_datagram
    }

    /// Return when the datagram arrived, from the clock of this computer.
    #[must_use]
    pub const fn received_at(&self) -> SystemTime {
        self.received_at
    }

    /// Take the datagram out, without a copy of it.
    #[must_use]
    pub fn into_raw_datagram(self) -> Vec<u8> {
        self.raw_datagram
    }
}

macro_rules! metadata_accessors {
    ($($event:ty),+ $(,)?) => { $(
        impl $event {
            /// Return envelope, datagram and time of receipt.
            #[must_use]
            pub const fn metadata(&self) -> &EventMetadata { &self.metadata }
        }
    )+ };
}

metadata_accessors!(
    VoiceHeaderEvent,
    TerminatorEvent,
    AudioEvent,
    EmbeddedDataEvent,
    SuperHeaderEvent,
    NoticeEvent,
    OtherEvent
);

impl VoiceHeaderEvent {
    /// Return who calls whom.
    #[must_use]
    pub const fn link_control(&self) -> FullLinkControl {
        self.link_control
    }

    /// Return the same as twelve bytes, as received.
    #[must_use]
    pub const fn data(&self) -> [u8; 12] {
        self.link_control.to_bytes()
    }
}

impl TerminatorEvent {
    /// Return who called whom, or `None` if the terminator was empty.
    #[must_use]
    pub const fn link_control(&self) -> Option<FullLinkControl> {
        self.link_control
    }

    /// Return the same as twelve bytes, as received.
    #[must_use]
    pub const fn data(&self) -> Option<[u8; 12]> {
        match self.link_control {
            Some(control) => Some(control.to_bytes()),
            None => None,
        }
    }
}

impl AudioEvent {
    /// Return the subtype of the packet, 0 to 6.
    #[must_use]
    pub const fn subtype(&self) -> DmrAudioSubtype {
        self.subtype
    }

    /// Return three AMBE+2 frames (mode 33) of 9 bytes and 20 ms each.
    #[must_use]
    pub const fn data(&self) -> [u8; 27] {
        self.data
    }
}

impl EmbeddedDataEvent {
    /// Return the bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Take the bytes out, without a copy of them.
    #[must_use]
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }
}

impl SuperHeaderEvent {
    /// Return who calls whom.
    #[must_use]
    pub const fn data(&self) -> dmr_rewind_core::SuperHeader {
        self.data
    }
}

impl NoticeEvent {
    /// Return the bytes of the notice.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Take the bytes out, without a copy of them.
    #[must_use]
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }
}

impl OtherEvent {
    /// Return what the packet is.
    #[must_use]
    pub const fn packet_type(&self) -> PacketType {
        self.packet_type
    }

    /// Return the content of the packet.
    #[must_use]
    pub const fn payload(&self) -> &Payload {
        &self.payload
    }

    /// Take the content out, without a copy of it.
    #[must_use]
    pub fn into_payload(self) -> Payload {
        self.payload
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PacketEnvelope {
    packet: Packet,
    raw_datagram: Vec<u8>,
    received_at: SystemTime,
}

/// A packet from the server, with the datagram that it came in.
///
/// Nothing of the datagram is lost: [`Self::metadata`] has all of its bytes.
///
/// ```
/// use std::time::SystemTime;
///
/// use dmr_rewind::{Event, EventKind};
/// use dmr_rewind_core::{
///     DmrAudioSubtype, Packet, PacketFlags, PacketType, Payload,
/// };
///
/// let datagram = Packet::new(
///     PacketType::DmrAudio(DmrAudioSubtype::new(6)?),
///     PacketFlags::REAL_TIME_1,
///     42.into(),
///     Payload::DmrAudio([0xa5; 27]),
/// )?
/// .to_bytes();
/// let event = Event::from_datagram(datagram, SystemTime::now())?;
/// assert_eq!(event.metadata().sequence().get(), 42);
/// if let EventKind::Audio(voice) = event.into_kind() {
///     assert_eq!(voice.data(), [0xa5; 27]);
/// }
/// # Ok::<(), dmr_rewind_core::CodecError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    kind: EventKind,
}

/// What arrived, from [`Event::kind`] or [`Event::into_kind`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EventKind {
    /// The voice of a call starts.
    VoiceHeader(VoiceHeaderEvent),
    /// The voice of a call ends.
    Terminator(TerminatorEvent),
    /// Voice of 60 ms.
    Audio(AudioEvent),
    /// Embedded data of the voice.
    EmbeddedData(EmbeddedDataEvent),
    /// The two sides of a call with their call signs. Not every call has it.
    SuperHeader(SuperHeaderEvent),
    /// Report of the server.
    Report(NoticeEvent),
    /// Failure that the server reports.
    Failure(NoticeEvent),
    /// The server is busy.
    BusyNotice(NoticeEvent),
    /// The server ended the session. The client is closed.
    Close(EventMetadata),
    /// Any other packet.
    Other(OtherEvent),
}

impl Event {
    /// Read a saved datagram the way the client reads a received one.
    ///
    /// `received_at` becomes [`EventMetadata::received_at`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Packet::from_bytes`].
    pub fn from_datagram(
        raw_datagram: Vec<u8>,
        received_at: SystemTime,
    ) -> Result<Self, dmr_rewind_core::CodecError> {
        let packet = Packet::from_bytes(&raw_datagram)?;
        Ok(Self::from_envelope(PacketEnvelope {
            packet,
            raw_datagram,
            received_at,
        }))
    }

    /// Return what arrived.
    #[must_use]
    pub const fn kind(&self) -> &EventKind {
        &self.kind
    }

    /// Take out what arrived, without a copy of it.
    #[must_use]
    pub fn into_kind(self) -> EventKind {
        self.kind
    }

    /// Return envelope, datagram and time of receipt.
    #[must_use]
    pub const fn metadata(&self) -> &EventMetadata {
        match &self.kind {
            EventKind::VoiceHeader(event) => &event.metadata,
            EventKind::Terminator(event) => &event.metadata,
            EventKind::Audio(event) => &event.metadata,
            EventKind::EmbeddedData(event) => &event.metadata,
            EventKind::SuperHeader(event) => &event.metadata,
            EventKind::Report(event) | EventKind::Failure(event) | EventKind::BusyNotice(event) => {
                &event.metadata
            }
            EventKind::Close(metadata) => metadata,
            EventKind::Other(event) => &event.metadata,
        }
    }

    fn from_envelope(envelope: PacketEnvelope) -> Self {
        let PacketEnvelope {
            packet,
            raw_datagram,
            received_at,
        } = envelope;
        let (header, payload) = packet.into_parts();
        let metadata = EventMetadata {
            sequence: header.sequence,
            flags: header.flags,
            payload_len: header.payload_len,
            raw_datagram,
            received_at,
        };
        let kind = match (header.packet_type, payload) {
            (PacketType::DmrVoiceHeader, Payload::DmrVoiceHeader(link_control)) => {
                EventKind::VoiceHeader(VoiceHeaderEvent {
                    metadata,
                    link_control,
                })
            }
            (PacketType::DmrTerminator, Payload::DmrTerminator(link_control)) => {
                EventKind::Terminator(TerminatorEvent {
                    metadata,
                    link_control,
                })
            }
            (PacketType::DmrAudio(subtype), Payload::DmrAudio(data)) => {
                EventKind::Audio(AudioEvent {
                    metadata,
                    subtype,
                    data,
                })
            }
            (PacketType::DmrEmbeddedData, Payload::DmrEmbeddedData(data)) => {
                EventKind::EmbeddedData(EmbeddedDataEvent { metadata, data })
            }
            (PacketType::SuperHeader, Payload::SuperHeader(data)) => {
                EventKind::SuperHeader(SuperHeaderEvent { metadata, data })
            }
            (PacketType::Report, Payload::Report(data)) => {
                EventKind::Report(NoticeEvent { metadata, data })
            }
            (PacketType::Failure, Payload::Failure(data)) => {
                EventKind::Failure(NoticeEvent { metadata, data })
            }
            (PacketType::BusyNotice, Payload::Busy(data)) => {
                EventKind::BusyNotice(NoticeEvent { metadata, data })
            }
            (PacketType::Close, Payload::Close) => EventKind::Close(metadata),
            (packet_type, payload) => EventKind::Other(OtherEvent {
                metadata,
                packet_type,
                payload,
            }),
        };
        Self { kind }
    }
}

/// Why the client could not connect, send or receive.
///
/// [`Client::next_event`] says after which error the session goes on.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A setting was refused.
    ///
    /// No method of [`Client`] returns it. It is there for functions that make
    /// a [`ClientConfig`] and return this error.
    #[error("invalid Open DMR Terminal configuration: {0}")]
    InvalidConfig(#[from] ConfigError),
    /// The socket could not be opened.
    #[error("bind UDP socket {address}: {source}")]
    Bind {
        /// Local address from [`ClientConfig::bind`].
        address: SocketAddr,
        /// Error of the operating system.
        #[source]
        source: io::Error,
    },
    /// The socket could not be connected to the server.
    #[error("connect UDP socket to {address}: {source}")]
    Connect {
        /// Address of the server.
        address: SocketAddr,
        /// Error of the operating system.
        #[source]
        source: io::Error,
    },
    /// A packet could not be sent. The client is closed.
    #[error("{operation}: {source}")]
    Send {
        /// The packet.
        operation: ControlOperation,
        /// Error of the operating system.
        #[source]
        source: io::Error,
    },
    /// The socket could not receive.
    #[error("receive from Open DMR Terminal master: {0}")]
    Receive(#[source] io::Error),
    /// The server sent a malformed datagram.
    #[error("REWIND codec: {0}")]
    Codec(#[from] dmr_rewind_core::CodecError),
    /// The server did not answer a login or a subscription in time.
    #[error("Open DMR Terminal {phase} timed out after {timeout:?}")]
    HandshakeTimeout {
        /// Answer that is missing, as text.
        phase: &'static str,
        /// Time from [`ClientConfig::timeout`].
        timeout: Duration,
    },
    /// The server answered a login or a subscription with a packet that does not
    /// belong there.
    #[error("unexpected {packet_type:?} packet while waiting for {phase}")]
    UnexpectedHandshakePacket {
        /// Answer that the client waited for, as text.
        phase: &'static str,
        /// Packet that came.
        packet_type: PacketType,
    },
    /// The server refused a login or a subscription, or ended the session
    /// instead.
    #[error("Open DMR Terminal handshake rejected: {message}")]
    HandshakeRejected {
        /// Text of the server, or what happened if it sent none.
        message: String,
    },
    /// A challenge of the server does not have four bytes.
    #[error("Open DMR Terminal challenge has {actual} bytes; exactly 4 required")]
    InvalidChallengeLength {
        /// Number of bytes that it has.
        actual: usize,
    },
    /// The server was silent for too long.
    #[error("Open DMR Terminal session timed out after {timeout:?}")]
    SessionTimeout {
        /// Time from [`ClientConfig::timeout`].
        timeout: Duration,
    },
    /// The time for [`Client::next_event_for`] is too long for the clock.
    #[error("deadline interval {duration:?} is too large")]
    InvalidWaitDuration {
        /// The time.
        duration: Duration,
    },
    /// More packets arrived during a login or a subscription than the client
    /// keeps.
    #[error(
        "Open DMR Terminal handshake backlog exceeded its limit: {events} events/{bytes} bytes (maximum {max_events}/{max_bytes})"
    )]
    PendingQueueOverflow {
        /// Number of packets with the one that is too many.
        events: usize,
        /// Number of their bytes.
        bytes: usize,
        /// [`MAX_PENDING_EVENTS`].
        max_events: usize,
        /// [`MAX_PENDING_BYTES`].
        max_bytes: usize,
    },
    /// The session has ended: the client was closed, the server closed it, or a
    /// packet could not be sent.
    #[error("Open DMR Terminal client is closed")]
    ClientClosed,
    /// A step of the socket took too long.
    #[error("{operation} exceeded its {timeout:?} deadline")]
    ControlTimeout {
        /// The step.
        operation: ControlOperation,
        /// Time from [`ClientConfig::send_timeout`].
        timeout: Duration,
    },
    /// An earlier call was dropped while the client sent a packet, so it is not
    /// known whether the server got it.
    #[error("a control send was interrupted; drop this client and reconnect")]
    ControlSendInterrupted,
}

/// A step of the socket that can fail or take too long.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlOperation {
    /// Open the socket.
    Bind,
    /// Connect the socket to the server.
    Connect,
    /// Send a keepalive.
    Keepalive,
    /// Send the answer to a challenge.
    Authentication,
    /// Send the request for a subscription.
    Subscription,
    /// Send the end of the session.
    Close,
}

impl fmt::Display for ControlOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bind => "bind UDP socket",
            Self::Connect => "connect UDP socket",
            Self::Keepalive => "send keepalive",
            Self::Authentication => "send authentication",
            Self::Subscription => "send subscription",
            Self::Close => "send close",
        })
    }
}

#[derive(Debug, Default)]
struct SequenceCounters {
    routine: u32,
    real_time_one: u32,
}

#[derive(Debug, Default)]
struct PendingEvents {
    events: VecDeque<Event>,
    datagram_bytes: usize,
}

impl PendingEvents {
    fn push(&mut self, event: Event) -> Result<(), Error> {
        let events = self.events.len().saturating_add(1);
        let bytes = self
            .datagram_bytes
            .saturating_add(event.metadata().raw_datagram.len());
        if events > MAX_PENDING_EVENTS || bytes > MAX_PENDING_BYTES {
            return Err(Error::PendingQueueOverflow {
                events,
                bytes,
                max_events: MAX_PENDING_EVENTS,
                max_bytes: MAX_PENDING_BYTES,
            });
        }
        self.datagram_bytes = bytes;
        self.events.push_back(event);
        Ok(())
    }

    fn pop(&mut self) -> Option<Event> {
        let event = self.events.pop_front()?;
        self.datagram_bytes = self
            .datagram_bytes
            .saturating_sub(event.metadata().raw_datagram.len());
        Some(event)
    }

    fn len(&self) -> usize {
        self.events.len()
    }

    const fn bytes(&self) -> usize {
        self.datagram_bytes
    }
}

impl SequenceCounters {
    const fn next(&mut self, flags: PacketFlags) -> TransportSequence {
        let counter = if flags.contains(PacketFlags::REAL_TIME_1) {
            &mut self.real_time_one
        } else {
            &mut self.routine
        };
        let sequence = *counter;
        *counter = counter.wrapping_add(1);
        TransportSequence::new(sequence)
    }
}

#[derive(Clone, Copy, Debug)]
enum RuntimeState {
    Operational,
    Authentication {
        deadline: Instant,
    },
    Subscription {
        deadline: Instant,
        acknowledged_index: usize,
    },
}

/// A session with a `BrandMeister` master server.
///
/// The client starts no task: it sends its keepalives while a call of
/// [`Self::next_event`] or [`Self::next_event_for`] waits, so make these calls
/// one after the other. The socket is connected to the server, and the
/// operating system drops datagrams from other addresses. The `Debug` output
/// has no password.
///
/// ```no_run
/// use dmr_rewind::{Client, ClientConfig, Error};
///
/// async fn first_event(config: ClientConfig) -> Result<(), Error> {
///     let mut client = Client::connect(config).await?;
///     println!("{:?}", client.next_event().await?.kind());
///     client.close().await
/// }
/// ```
pub struct Client {
    socket: UdpSocket,
    server: SocketAddr,
    dmr_id: SubscriberId,
    password: String,
    description: Vec<u8>,
    subscriptions: Vec<Subscription>,
    timeout: Duration,
    keepalive_interval: Duration,
    send_timeout: Duration,
    sequences: SequenceCounters,
    pending: PendingEvents,
    last_valid_packet: Instant,
    next_keepalive: Instant,
    receive_buffer: Vec<u8>,
    runtime_state: RuntimeState,
    closed: bool,
    control_pending: bool,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("server", &self.server)
            .field("dmr_id", &self.dmr_id)
            .field("password", &"[REDACTED]")
            .field("description", &self.description)
            .field("subscriptions", &self.subscriptions)
            .field("timeout", &self.timeout)
            .field("keepalive_interval", &self.keepalive_interval)
            .field("receive_buffer_capacity", &self.receive_buffer.capacity())
            .field("pending_events", &self.pending.len())
            .field("pending_datagram_bytes", &self.pending.bytes())
            .field("runtime_state", &self.runtime_state)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Open a socket, log in and ask for all subscriptions.
    ///
    /// The subscriptions go out one after the other, each after the server has
    /// confirmed the one before. Every answer of the server may take
    /// [`ClientConfig::timeout`], and every step of the socket
    /// [`ClientConfig::send_timeout`]; there is no limit for all of them
    /// together. [`Self::next_event`] returns the packets of calls that arrive
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Bind`], [`Error::Connect`], [`Error::Send`],
    /// [`Error::Receive`] or [`Error::ControlTimeout`] when the network fails,
    /// [`Error::HandshakeTimeout`] or [`Error::HandshakeRejected`] when the
    /// server does not answer or refuses, and [`Error::Codec`],
    /// [`Error::InvalidChallengeLength`] or
    /// [`Error::UnexpectedHandshakePacket`] when it breaks the protocol. Too
    /// many packets meanwhile are [`Error::PendingQueueOverflow`].
    ///
    /// # Cancellation
    ///
    /// Dropping the future closes the socket. The server is not told.
    pub async fn connect(config: ClientConfig) -> Result<Self, Error> {
        let socket = bounded_control(
            UdpSocket::bind(config.bind),
            config.send_timeout,
            ControlOperation::Bind,
        )
        .await
        .map_err(|error| match error {
            ControlFailure::Io(source) => Error::Bind {
                address: config.bind,
                source,
            },
            ControlFailure::Deadline(error) => error,
        })?;
        bounded_control(
            socket.connect(config.server),
            config.send_timeout,
            ControlOperation::Connect,
        )
        .await
        .map_err(|error| match error {
            ControlFailure::Io(source) => Error::Connect {
                address: config.server,
                source,
            },
            ControlFailure::Deadline(error) => error,
        })?;

        let now = Instant::now();
        let mut client = Self {
            socket,
            server: config.server,
            dmr_id: config.dmr_id,
            password: config.password,
            description: config.description.into_bytes(),
            subscriptions: config.subscriptions,
            timeout: config.timeout,
            keepalive_interval: config.keepalive_interval,
            send_timeout: config.send_timeout,
            sequences: SequenceCounters::default(),
            pending: PendingEvents::default(),
            last_valid_packet: now,
            next_keepalive: deadline_after(now, config.keepalive_interval)?,
            receive_buffer: vec![0_u8; MAX_DATAGRAM_LEN + 1],
            runtime_state: RuntimeState::Operational,
            closed: false,
            control_pending: false,
        };

        client.send_keepalive().await?;
        let challenge = client.await_challenge().await?;
        client.finish_authentication(challenge).await?;
        client.subscribe_all().await?;
        client.next_keepalive = deadline_after(Instant::now(), client.keepalive_interval)?;
        Ok(client)
    }

    /// Return the address of the server.
    #[must_use]
    pub const fn server_addr(&self) -> SocketAddr {
        self.server
    }

    /// Return the local address and port of the socket.
    ///
    /// # Errors
    ///
    /// Returns the error of the operating system.
    pub fn local_addr(&self) -> Result<SocketAddr, io::Error> {
        self.socket.local_addr()
    }

    /// Return whether the session has ended, because one side closed it or a
    /// packet could not be sent completely.
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        self.closed || self.control_pending
    }

    /// Wait for the next packet, and keep the session alive meanwhile.
    ///
    /// The client does not return the confirmations of its keepalives. When the
    /// server sends a new challenge, it logs in and subscribes again, and
    /// returns the packets of calls that arrive meanwhile afterwards.
    ///
    /// # Errors
    ///
    /// After [`Error::Codec`] the session goes on, and the next call waits for
    /// the next packet. After every other error drop the client and connect
    /// again: [`Error::SessionTimeout`] when the server was silent,
    /// [`Error::Receive`], [`Error::Send`] or [`Error::ControlTimeout`] when the
    /// network failed, [`Error::ClientClosed`] when the session has ended, and
    /// those of [`Self::connect`] when a new login fails.
    ///
    /// # Cancellation
    ///
    /// Dropping the future while it waits loses no packet. Dropping it while it
    /// sends one ends the session: the next call returns
    /// [`Error::ControlSendInterrupted`]. Use [`Self::next_event_for`] for a
    /// limited wait.
    pub async fn next_event(&mut self) -> Result<Event, Error> {
        loop {
            if let Some(event) = self.next_event_until(None).await? {
                return Ok(event);
            }
        }
    }

    /// Wait for the next packet, but not longer than `max_wait`.
    ///
    /// Returns `Ok(None)` when none came. A packet that the client has started to
    /// send is finished first, so the call can take
    /// [`ClientConfig::send_timeout`] longer. Everything else is as with
    /// [`Self::next_event`], also a login that goes on over several calls.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidWaitDuration`] when `max_wait` is too long for the
    /// clock, which leaves the session as it is, and the errors of
    /// [`Self::next_event`].
    pub async fn next_event_for(&mut self, max_wait: Duration) -> Result<Option<Event>, Error> {
        let caller_deadline = Instant::now()
            .checked_add(max_wait)
            .ok_or(Error::InvalidWaitDuration { duration: max_wait })?;
        self.next_event_until(Some(caller_deadline)).await
    }

    async fn next_event_until(
        &mut self,
        caller_deadline: Option<Instant>,
    ) -> Result<Option<Event>, Error> {
        ensure_usable(self.control_pending, &mut self.closed)?;
        if matches!(self.runtime_state, RuntimeState::Operational)
            && let Some(event) = self.pending.pop()
        {
            return Ok(Some(event));
        }

        loop {
            if caller_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(None);
            }
            let timeout_deadline = deadline_after(self.last_valid_packet, self.timeout)?;
            let state_deadline = match self.runtime_state {
                RuntimeState::Operational => self.next_keepalive,
                RuntimeState::Authentication { deadline }
                | RuntimeState::Subscription { deadline, .. } => deadline,
            };
            let protocol_deadline = timeout_deadline.min(state_deadline);
            let deadline =
                caller_deadline.map_or(protocol_deadline, |caller| caller.min(protocol_deadline));
            if let Ok(result) = timeout_at(deadline, self.receive()).await {
                let envelope = result?;
                if let Some(event) = self.handle_runtime_packet(envelope).await? {
                    return Ok(Some(event));
                }
                continue;
            }

            let now = Instant::now();
            if now >= timeout_deadline {
                return Err(Error::SessionTimeout {
                    timeout: self.timeout,
                });
            }
            if let Some(error) = self.runtime_handshake_timeout(now) {
                return Err(error);
            }
            if caller_deadline.is_some_and(|caller| now >= caller) {
                return Ok(None);
            }
            if matches!(self.runtime_state, RuntimeState::Operational) {
                self.send_keepalive().await?;
                self.next_keepalive = deadline_after(now, self.keepalive_interval)?;
            }
        }
    }

    async fn handle_runtime_packet(
        &mut self,
        envelope: PacketEnvelope,
    ) -> Result<Option<Event>, Error> {
        match self.runtime_state {
            RuntimeState::Operational => self.handle_operational_packet(envelope).await,
            RuntimeState::Authentication { deadline } => {
                self.handle_authentication_packet(envelope, deadline).await
            }
            RuntimeState::Subscription {
                acknowledged_index, ..
            } => {
                self.handle_subscription_packet(envelope, acknowledged_index)
                    .await
            }
        }
    }

    async fn handle_operational_packet(
        &mut self,
        envelope: PacketEnvelope,
    ) -> Result<Option<Event>, Error> {
        match envelope.packet.payload() {
            Payload::KeepAlive(_) => Ok(None),
            Payload::Challenge(challenge) => {
                self.begin_runtime_authentication(challenge, None).await?;
                Ok(None)
            }
            Payload::Close => {
                self.closed = true;
                Ok(Some(Event::from_envelope(envelope)))
            }
            _ => Ok(Some(Event::from_envelope(envelope))),
        }
    }

    async fn handle_authentication_packet(
        &mut self,
        envelope: PacketEnvelope,
        deadline: Instant,
    ) -> Result<Option<Event>, Error> {
        let phase = "authentication acknowledgement";
        match envelope.packet.payload() {
            Payload::KeepAlive(_) => {
                self.begin_runtime_subscriptions().await?;
                Ok(self.pending_event_if_recovered())
            }
            Payload::Challenge(challenge) => {
                self.begin_runtime_authentication(challenge, Some(deadline))
                    .await?;
                Ok(None)
            }
            Payload::Close => {
                self.closed = true;
                Ok(Some(Event::from_envelope(envelope)))
            }
            Payload::Failure(message) => Err(handshake_rejection(message)),
            _ if is_operational(&envelope.packet) => {
                self.queue_pending(envelope)?;
                Ok(None)
            }
            _ => Err(Error::UnexpectedHandshakePacket {
                phase,
                packet_type: envelope.packet.header().packet_type,
            }),
        }
    }

    async fn handle_subscription_packet(
        &mut self,
        envelope: PacketEnvelope,
        acknowledged_index: usize,
    ) -> Result<Option<Event>, Error> {
        let phase = "subscription acknowledgement";
        match envelope.packet.payload() {
            Payload::Subscription(acknowledgement)
                if self
                    .subscriptions
                    .get(acknowledged_index)
                    .copied()
                    .is_some_and(|expected| {
                        subscription_acknowledges(*acknowledgement, expected)
                    }) =>
            {
                self.advance_runtime_subscription(acknowledged_index)
                    .await?;
                Ok(self.pending_event_if_recovered())
            }
            Payload::Subscription(_) | Payload::KeepAlive(_) => Ok(None),
            Payload::Challenge(challenge) => {
                self.begin_runtime_authentication(challenge, None).await?;
                Ok(None)
            }
            Payload::Close => {
                self.closed = true;
                Ok(Some(Event::from_envelope(envelope)))
            }
            Payload::Failure(message) => Err(handshake_rejection(message)),
            _ if is_operational(&envelope.packet) => {
                self.queue_pending(envelope)?;
                Ok(None)
            }
            _ => Err(Error::UnexpectedHandshakePacket {
                phase,
                packet_type: envelope.packet.header().packet_type,
            }),
        }
    }

    async fn begin_runtime_authentication(
        &mut self,
        challenge: &[u8],
        existing_deadline: Option<Instant>,
    ) -> Result<(), Error> {
        let challenge = challenge_bytes(challenge)?;
        let deadline = match existing_deadline {
            Some(deadline) => deadline,
            None => deadline_after(Instant::now(), self.timeout)?,
        };
        let digest = authentication_digest(&challenge, self.password.as_bytes());
        self.runtime_state = RuntimeState::Authentication { deadline };
        self.send_payload(
            PacketType::Authentication,
            Payload::Authentication(digest),
            ControlOperation::Authentication,
        )
        .await
    }

    async fn begin_runtime_subscriptions(&mut self) -> Result<(), Error> {
        let Some(subscription) = self.subscriptions.first().copied() else {
            self.finish_runtime_recovery()?;
            return Ok(());
        };
        self.send_runtime_subscription(0, subscription).await
    }

    async fn advance_runtime_subscription(
        &mut self,
        acknowledged_index: usize,
    ) -> Result<(), Error> {
        let next_index = acknowledged_index.saturating_add(1);
        let Some(subscription) = self.subscriptions.get(next_index).copied() else {
            self.finish_runtime_recovery()?;
            return Ok(());
        };
        self.send_runtime_subscription(next_index, subscription)
            .await
    }

    async fn send_runtime_subscription(
        &mut self,
        index: usize,
        subscription: Subscription,
    ) -> Result<(), Error> {
        self.runtime_state = RuntimeState::Subscription {
            deadline: deadline_after(Instant::now(), self.timeout)?,
            acknowledged_index: index,
        };
        self.send_subscription(subscription).await
    }

    fn finish_runtime_recovery(&mut self) -> Result<(), Error> {
        let next_keepalive = deadline_after(Instant::now(), self.keepalive_interval)?;
        self.runtime_state = RuntimeState::Operational;
        self.next_keepalive = next_keepalive;
        Ok(())
    }

    fn pending_event_if_recovered(&mut self) -> Option<Event> {
        if matches!(self.runtime_state, RuntimeState::Operational) {
            self.pending.pop()
        } else {
            None
        }
    }

    fn runtime_handshake_timeout(&self, now: Instant) -> Option<Error> {
        let (phase, deadline) = match self.runtime_state {
            RuntimeState::Operational => return None,
            RuntimeState::Authentication { deadline } => {
                ("authentication acknowledgement", deadline)
            }
            RuntimeState::Subscription { deadline, .. } => {
                ("subscription acknowledgement", deadline)
            }
        };
        (now >= deadline).then_some(Error::HandshakeTimeout {
            phase,
            timeout: self.timeout,
        })
    }

    /// Tell the server that the session ends.
    ///
    /// The call does not wait for an answer. On a client that is already closed
    /// it does nothing. The socket stays open until the client is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Send`] or [`Error::ControlTimeout`] when the packet could
    /// not be sent, and [`Error::ControlSendInterrupted`] when an earlier call
    /// was dropped while it sent. The client is closed in each case.
    ///
    /// # Cancellation
    ///
    /// When the future is dropped while it sends, it is not known whether the
    /// server was told. The next call returns [`Error::ControlSendInterrupted`].
    pub async fn close(&mut self) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        if self.control_pending {
            self.closed = true;
            return Err(Error::ControlSendInterrupted);
        }
        self.send_payload(PacketType::Close, Payload::Close, ControlOperation::Close)
            .await?;
        self.closed = true;
        Ok(())
    }

    async fn await_challenge(&mut self) -> Result<[u8; 4], Error> {
        let phase = "authentication challenge";
        let deadline = deadline_after(Instant::now(), self.timeout)?;
        loop {
            let envelope = self.receive_handshake(deadline, phase).await?;
            match envelope.packet.payload() {
                Payload::Challenge(challenge) => return challenge_bytes(challenge),
                Payload::Close => return Err(remote_close_rejection()),
                Payload::Failure(message) => {
                    return Err(handshake_rejection(message));
                }
                _ if is_operational(&envelope.packet) => {
                    self.queue_pending(envelope)?;
                }
                _ => {
                    return Err(Error::UnexpectedHandshakePacket {
                        phase,
                        packet_type: envelope.packet.header().packet_type,
                    });
                }
            }
        }
    }

    async fn finish_authentication(&mut self, mut challenge: [u8; 4]) -> Result<(), Error> {
        let phase = "authentication acknowledgement";
        let deadline = deadline_after(Instant::now(), self.timeout)?;
        loop {
            let digest = authentication_digest(&challenge, self.password.as_bytes());
            self.send_payload(
                PacketType::Authentication,
                Payload::Authentication(digest),
                ControlOperation::Authentication,
            )
            .await?;

            loop {
                let envelope = self.receive_handshake(deadline, phase).await?;
                match envelope.packet.payload() {
                    Payload::KeepAlive(_) => return Ok(()),
                    Payload::Challenge(replacement) => {
                        challenge = challenge_bytes(replacement)?;
                        break;
                    }
                    Payload::Close => return Err(remote_close_rejection()),
                    Payload::Failure(message) => {
                        return Err(handshake_rejection(message));
                    }
                    _ if is_operational(&envelope.packet) => {
                        self.queue_pending(envelope)?;
                    }
                    _ => {
                        return Err(Error::UnexpectedHandshakePacket {
                            phase,
                            packet_type: envelope.packet.header().packet_type,
                        });
                    }
                }
            }
        }
    }

    async fn subscribe_all(&mut self) -> Result<(), Error> {
        let subscriptions = self.subscriptions.clone();
        'restart: loop {
            for subscription in &subscriptions {
                self.send_subscription(*subscription).await?;
                if self.await_subscription_ack(*subscription).await? {
                    continue 'restart;
                }
            }
            return Ok(());
        }
    }

    /// Return `true` after a new login, which needs all subscriptions again.
    async fn await_subscription_ack(&mut self, expected: Subscription) -> Result<bool, Error> {
        let phase = "subscription acknowledgement";
        let deadline = deadline_after(Instant::now(), self.timeout)?;
        loop {
            let envelope = self.receive_handshake(deadline, phase).await?;
            match envelope.packet.payload() {
                Payload::Subscription(acknowledgement)
                    if subscription_acknowledges(*acknowledgement, expected) =>
                {
                    return Ok(false);
                }
                Payload::Subscription(_) | Payload::KeepAlive(_) => {}
                Payload::Challenge(challenge) => {
                    self.finish_authentication(challenge_bytes(challenge)?)
                        .await?;
                    return Ok(true);
                }
                Payload::Close => return Err(remote_close_rejection()),
                Payload::Failure(message) => {
                    return Err(handshake_rejection(message));
                }
                _ if is_operational(&envelope.packet) => {
                    self.queue_pending(envelope)?;
                }
                _ => {
                    return Err(Error::UnexpectedHandshakePacket {
                        phase,
                        packet_type: envelope.packet.header().packet_type,
                    });
                }
            }
        }
    }

    async fn send_subscription(&mut self, subscription: Subscription) -> Result<(), Error> {
        let wire = WireSubscription {
            session_type: subscription.kind.into(),
            target: subscription.destination_id.into(),
        };
        self.send_payload(
            PacketType::Subscription,
            Payload::Subscription(Some(wire)),
            ControlOperation::Subscription,
        )
        .await
    }

    fn queue_pending(&mut self, envelope: PacketEnvelope) -> Result<(), Error> {
        self.pending.push(Event::from_envelope(envelope))
    }

    async fn send_keepalive(&mut self) -> Result<(), Error> {
        let description = self.description.clone();
        self.send_payload(
            PacketType::KeepAlive,
            Payload::KeepAlive(Some(VersionData {
                remote_id: self.dmr_id.get().into(),
                service: ServiceCode::OPEN_TERMINAL,
                description,
            })),
            ControlOperation::Keepalive,
        )
        .await
    }

    async fn send_payload(
        &mut self,
        packet_type: PacketType,
        payload: Payload,
        operation: ControlOperation,
    ) -> Result<(), Error> {
        let flags = PacketFlags::NONE;
        let packet = Packet::new(packet_type, flags, self.sequences.next(flags), payload)?;
        let datagram = packet.to_bytes();
        complete_control_send(
            &mut self.control_pending,
            &mut self.closed,
            self.socket.send(&datagram),
            datagram.len(),
            self.send_timeout,
            operation,
        )
        .await
    }

    async fn receive_handshake(
        &mut self,
        deadline: Instant,
        phase: &'static str,
    ) -> Result<PacketEnvelope, Error> {
        match timeout_at(deadline, self.receive()).await {
            Ok(result) => result,
            Err(_) => Err(Error::HandshakeTimeout {
                phase,
                timeout: self.timeout,
            }),
        }
    }

    async fn receive(&mut self) -> Result<PacketEnvelope, Error> {
        let received = self
            .socket
            .recv(&mut self.receive_buffer)
            .await
            .map_err(Error::Receive)?;
        let datagram = self
            .receive_buffer
            .get(..received)
            .ok_or_else(|| {
                Error::Receive(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "UDP receive length exceeded its buffer",
                ))
            })?
            .to_vec();
        let packet = Packet::from_bytes(&datagram)?;
        self.last_valid_packet = Instant::now();
        Ok(PacketEnvelope {
            packet,
            raw_datagram: datagram,
            received_at: SystemTime::now(),
        })
    }
}

const fn is_operational(packet: &Packet) -> bool {
    !matches!(
        packet.header().packet_type,
        PacketType::KeepAlive
            | PacketType::Close
            | PacketType::Challenge
            | PacketType::Authentication
            | PacketType::Configuration
            | PacketType::Subscription
            | PacketType::Cancelling
    )
}

fn deadline_after(start: Instant, duration: Duration) -> Result<Instant, Error> {
    start
        .checked_add(duration)
        .ok_or(Error::InvalidWaitDuration { duration })
}

const fn ensure_usable(control_pending: bool, closed: &mut bool) -> Result<(), Error> {
    if control_pending {
        *closed = true;
        return Err(Error::ControlSendInterrupted);
    }
    if *closed {
        Err(Error::ClientClosed)
    } else {
        Ok(())
    }
}

async fn complete_control_send(
    pending: &mut bool,
    closed: &mut bool,
    future: impl Future<Output = io::Result<usize>>,
    length: usize,
    budget: Duration,
    operation: ControlOperation,
) -> Result<(), Error> {
    *pending = true;
    let result = bounded_control(future, budget, operation).await;
    *pending = false;
    let sent = match result {
        Ok(sent) => sent,
        Err(error) => {
            *closed = true;
            return Err(match error {
                ControlFailure::Io(source) => Error::Send { operation, source },
                ControlFailure::Deadline(error) => error,
            });
        }
    };
    if sent != length {
        *closed = true;
        return Err(Error::Send {
            operation,
            source: io::Error::new(
                io::ErrorKind::WriteZero,
                "UDP socket reported a partial datagram send",
            ),
        });
    }
    Ok(())
}

#[derive(Debug)]
enum ControlFailure {
    Io(io::Error),
    Deadline(Error),
}

/// Run one step of the socket for at most `budget`.
async fn bounded_control<T>(
    operation: impl Future<Output = io::Result<T>>,
    budget: Duration,
    kind: ControlOperation,
) -> Result<T, ControlFailure> {
    let deadline = deadline_after(Instant::now(), budget).map_err(ControlFailure::Deadline)?;
    timeout_at(deadline, operation)
        .await
        .map_err(|_| {
            ControlFailure::Deadline(Error::ControlTimeout {
                operation: kind,
                timeout: budget,
            })
        })?
        .map_err(ControlFailure::Io)
}

fn subscription_acknowledges(
    acknowledgement: Option<WireSubscription>,
    expected: Subscription,
) -> bool {
    let wire_expected = WireSubscription {
        session_type: expected.kind.into(),
        target: expected.destination_id.into(),
    };
    acknowledgement.is_none_or(|actual| actual == wire_expected)
}

fn challenge_bytes(challenge: &[u8]) -> Result<[u8; 4], Error> {
    challenge
        .try_into()
        .map_err(|_| Error::InvalidChallengeLength {
            actual: challenge.len(),
        })
}

fn handshake_rejection(message: &[u8]) -> Error {
    let text = String::from_utf8_lossy(message).trim().to_owned();
    Error::HandshakeRejected {
        message: if text.is_empty() {
            "master sent an empty failure notice".to_owned()
        } else {
            text
        },
    }
}

fn remote_close_rejection() -> Error {
    Error::HandshakeRejected {
        message: "master closed the session".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dmr_rewind_core::SessionType;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn queued_event(raw_datagram_len: usize) -> Event {
        Event {
            kind: EventKind::Report(NoticeEvent {
                metadata: EventMetadata {
                    sequence: TransportSequence::new(0),
                    flags: PacketFlags::NONE,
                    payload_len: 0,
                    raw_datagram: vec![0; raw_datagram_len],
                    received_at: SystemTime::UNIX_EPOCH,
                },
                data: Vec::new(),
            }),
        }
    }

    #[test]
    fn pending_events_enforce_event_count_without_mutating_on_rejection() {
        let mut pending = PendingEvents::default();
        for _ in 0..MAX_PENDING_EVENTS {
            assert!(
                pending.push(queued_event(0)).is_ok(),
                "every insertion through the count limit must succeed"
            );
        }

        let Err(error) = pending.push(queued_event(0)) else {
            unreachable!("one event beyond the limit must be rejected");
        };
        assert!(
            matches!(
                error,
                Error::PendingQueueOverflow {
                    events,
                    bytes: 0,
                    max_events: MAX_PENDING_EVENTS,
                    max_bytes: MAX_PENDING_BYTES,
                } if events == MAX_PENDING_EVENTS + 1
            ),
            "overflow must report the rejected count and configured limits"
        );
        assert_eq!(
            pending.len(),
            MAX_PENDING_EVENTS,
            "rejection must leave the event count unchanged"
        );
        assert_eq!(pending.bytes(), 0, "zero-byte events must not add bytes");
    }

    #[test]
    fn pending_events_enforce_exact_datagram_byte_count() {
        let mut pending = PendingEvents::default();
        let full_datagrams = MAX_PENDING_BYTES / MAX_DATAGRAM_LEN;
        let remainder = MAX_PENDING_BYTES % MAX_DATAGRAM_LEN;

        for _ in 0..full_datagrams {
            assert!(
                pending.push(queued_event(MAX_DATAGRAM_LEN)).is_ok(),
                "whole datagrams within the byte limit must succeed"
            );
        }
        if remainder > 0 {
            assert!(
                pending.push(queued_event(remainder)).is_ok(),
                "the remainder through the exact byte limit must succeed"
            );
        }
        assert_eq!(
            pending.bytes(),
            MAX_PENDING_BYTES,
            "queue accounting must reach the exact byte limit"
        );

        let event_count = pending.len();
        let Err(error) = pending.push(queued_event(1)) else {
            unreachable!("one byte beyond the limit must be rejected");
        };
        assert!(
            matches!(
                error,
                Error::PendingQueueOverflow {
                    events,
                    bytes,
                    max_events: MAX_PENDING_EVENTS,
                    max_bytes: MAX_PENDING_BYTES,
                } if events == event_count + 1 && bytes == MAX_PENDING_BYTES + 1
            ),
            "overflow must report the rejected byte and event totals"
        );
        assert_eq!(
            pending.len(),
            event_count,
            "byte-limit rejection must leave the count unchanged"
        );
        assert_eq!(
            pending.bytes(),
            MAX_PENDING_BYTES,
            "byte-limit rejection must leave byte accounting unchanged"
        );

        let Some(popped) = pending.pop() else {
            unreachable!("queue must contain a datagram");
        };
        assert_eq!(
            popped.metadata().raw_datagram.len(),
            MAX_DATAGRAM_LEN,
            "the queue must preserve FIFO event order"
        );
        assert_eq!(
            pending.bytes(),
            MAX_PENDING_BYTES - MAX_DATAGRAM_LEN,
            "popping must release the exact retained datagram bytes"
        );
    }

    #[test]
    fn subscription_ack_must_be_generic_or_match_the_outstanding_request() -> TestResult {
        let expected = Subscription::group(DestinationId::new(91)?);
        assert!(
            subscription_acknowledges(None, expected),
            "a generic acknowledgement is protocol-compatible"
        );
        assert!(
            subscription_acknowledges(
                Some(WireSubscription {
                    session_type: SessionType::GroupVoice,
                    target: 91.into(),
                }),
                expected,
            ),
            "an exact echoed acknowledgement must be accepted"
        );
        assert!(
            !subscription_acknowledges(
                Some(WireSubscription {
                    session_type: SessionType::PrivateVoice,
                    target: 91.into(),
                }),
                expected,
            ),
            "an acknowledgement for another session type must be ignored"
        );
        assert!(
            !subscription_acknowledges(
                Some(WireSubscription {
                    session_type: SessionType::GroupVoice,
                    target: 92.into(),
                }),
                expected,
            ),
            "an acknowledgement for another target must be ignored"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn blocked_control_send_expires_and_retires_the_session() -> TestResult {
        let mut pending = false;
        let mut closed = false;
        let budget = Duration::from_millis(10);
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            complete_control_send(
                &mut pending,
                &mut closed,
                std::future::pending(),
                18,
                budget,
                ControlOperation::Close,
            ),
        )
        .await?;
        assert!(
            matches!(result, Err(Error::ControlTimeout { operation: ControlOperation::Close, timeout }) if timeout == budget),
            "result {result:?}"
        );
        assert!(!pending, "completed timeout clears the in-flight marker");
        assert!(closed, "an unconfirmed control send ends the local session");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_control_send_poisoned_session_cannot_resume() {
        let mut pending = false;
        let mut closed = false;
        let result = tokio::time::timeout(
            Duration::from_millis(1),
            complete_control_send(
                &mut pending,
                &mut closed,
                std::future::pending(),
                18,
                Duration::from_secs(5),
                ControlOperation::Authentication,
            ),
        )
        .await;
        assert!(
            result.is_err(),
            "the outer caller cancelled an unfinished send"
        );
        assert!(
            pending,
            "cancellation must retain the unfinished-send marker"
        );
        assert!(matches!(
            ensure_usable(pending, &mut closed),
            Err(Error::ControlSendInterrupted)
        ));
        assert!(
            closed,
            "interrupted control sends require a fresh connection"
        );
        let valid = bounded_control(
            std::future::ready(Ok(7)),
            Duration::from_secs(1),
            ControlOperation::Bind,
        )
        .await;
        assert!(matches!(valid, Ok(7)), "ordinary completion remains usable");
    }

    #[tokio::test]
    async fn failed_or_partial_control_send_cannot_resume() {
        for result in [
            Ok(17),
            Err(io::Error::new(io::ErrorKind::ConnectionRefused, "fixture")),
        ] {
            let mut pending = false;
            let mut closed = false;
            let outcome = complete_control_send(
                &mut pending,
                &mut closed,
                std::future::ready(result),
                18,
                Duration::from_secs(1),
                ControlOperation::Keepalive,
            )
            .await;
            assert!(
                matches!(
                    outcome,
                    Err(Error::Send {
                        operation: ControlOperation::Keepalive,
                        ..
                    })
                ),
                "{outcome:?}"
            );
            assert!(!pending, "returned sends clear their in-flight marker");
            assert!(
                closed,
                "a send without a complete datagram ends the session"
            );
            assert!(matches!(
                ensure_usable(pending, &mut closed),
                Err(Error::ClientClosed)
            ));
        }
    }
}
