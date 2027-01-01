//! One protocol of a reflector.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway_core::NullSink;
use dstar_gateway_core::codec::{DecodeError, HEADER_COPIES, Packet, VoicePacket};
use dstar_gateway_core::session::client::VoiceEndReason;
use dstar_gateway_core::session::server::{RejectReason, ServerEvent, UnlinkReason};
use dstar_gateway_core::session::{Transmit, is_datagram_error};
use dstar_gateway_core::types::{Module, ProtocolKind, StreamId};
use tokio::net::UdpSocket;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex, broadcast, watch};

use super::fanout::{fan_out_voice, send_datagram};
use super::report::{ReflectorEvent, report};
use super::streams::{ActiveStreams, LostStream, StreamSource};
use super::transcode::{CrossProtocolEvent, reported_voice, transcode_voice};
use super::wire::{keepalive, refusal};
use crate::client_pool::{ClientHandle, ClientPool, ClientSnapshot, UnhealthyOutcome};
use crate::reflector::{AccessPolicy, ClientAuthorizer, LinkAttempt, ReflectorConfig};

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;

/// Shortest time between two calls of [`ProtocolEndpoint::handle_tick`] by
/// [`ProtocolEndpoint::run`].
const MIN_SWEEP_PERIOD: Duration = Duration::from_millis(100);

/// What follows from a datagram of a station, or from the time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EndpointOutcome {
    /// What happened.
    pub events: Vec<ServerEvent>,
    /// Datagrams to send: answers and keepalives. A `DExtra` station that links
    /// during a stream also gets the header of that stream.
    pub datagrams: Vec<Transmit>,
    /// Voice to forward, in this order. A datagram with voice adds nothing if
    /// nobody gets it, because another station has the module, because the
    /// stream has not started, or because it is one more copy of the header. A
    /// stream that stops without an end adds the end that its station has not
    /// sent.
    pub voice: Vec<VoiceRoute>,
}

impl EndpointOutcome {
    /// Adds what follows from the next step.
    fn extend(&mut self, next: Self) {
        self.events.extend(next.events);
        self.datagrams.extend(next.datagrams);
        self.voice.extend(next.voice);
    }
}

/// Voice for the members of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceRoute {
    /// The module. Every member gets the packets except the station that talks.
    pub module: Module,
    /// Address of the station that talks.
    pub talker: SocketAddr,
    /// Stream that the voice belongs to.
    pub stream_id: StreamId,
    /// Packets for each of the members, in this order: the datagram as it was
    /// received, [`HEADER_COPIES`] times if it is the header that opens the
    /// stream, or an end that the endpoint has written. In `DPlus`, the header
    /// follows after every 21st frame, for members who linked during the stream.
    pub packets: Vec<Vec<u8>>,
}

/// Why a reflector or one of its endpoints failed.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum ReflectorError {
    /// The UDP address of a protocol cannot be used, for example because
    /// another program has the port.
    #[error("cannot bind UDP address {address}: {source}")]
    Bind {
        /// The address.
        address: SocketAddr,
        /// Error of the operating system.
        source: std::io::Error,
    },
    /// The UDP socket of a protocol failed.
    #[error("receiving {protocol} packets failed: {source}")]
    Receive {
        /// The protocol.
        protocol: ProtocolKind,
        /// Error of the operating system.
        source: std::io::Error,
    },
    /// Another call of [`ProtocolEndpoint::run`] serves this endpoint.
    #[error("the endpoint is running already")]
    AlreadyRunning,
    /// The clock cannot represent the end of the shortest of the configured
    /// times.
    #[error("a time of {0:?} is too long")]
    DeadlineOverflow(Duration),
    /// The task of an endpoint panicked, or its runtime was shut down.
    #[error("the task of an endpoint failed: {0}")]
    Task(#[source] tokio::task::JoinError),
    /// Endpoints of a reflector failed, and it has stopped.
    #[error("{}", one_after_the_other(failures))]
    Endpoints {
        /// The error of each of them. The first one stopped the reflector.
        failures: Vec<Self>,
    },
}

fn one_after_the_other(failures: &[ReflectorError]) -> String {
    let texts: Vec<String> = failures.iter().map(ToString::to_string).collect();
    texts.join("; ")
}

/// The stations of a reflector that speak one protocol.
///
/// A station becomes a client when it asks for a link and the limits of the
/// [`ReflectorConfig`] and the [`ClientAuthorizer`] allow it. It stays one
/// until it unlinks, a request of it is refused, it falls silent, or it cannot
/// be reached. A request for another module, or with another callsign, replaces
/// the link that it has.
///
/// Each module carries one stream at a time. The station that starts first has
/// the module until its stream ends or stalls, or until its link ends. The
/// members of the module get an end in each of these cases. A stream that
/// another station has begun in the meantime starts when its header comes again
/// after that. The events report the start and the end of every stream that a
/// module carries.
///
/// A [`Reflector`](crate::Reflector) has an endpoint for each protocol. A
/// program uses one directly if its packets do not come from a UDP socket:
/// [`Self::handle_inbound`] takes a datagram and [`Self::handle_tick`] the
/// time, and both return what happened and what the program has to send.
/// Neither does I/O or reads a clock.
///
/// ```
/// use std::sync::Arc;
/// use std::time::Instant;
///
/// use dstar_gateway_core::{Module, ProtocolKind, Transmit};
/// use dstar_gateway_server::{AllowAllAuthorizer, ProtocolEndpoint, ReflectorConfig};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let config = ReflectorConfig::builder()
///     .callsign("XRF999".parse()?)
///     .modules([Module::C])
///     .bind("127.0.0.1:30001".parse()?)
///     .build()?;
/// let endpoint =
///     ProtocolEndpoint::new(ProtocolKind::DExtra, config, Arc::new(AllowAllAuthorizer));
///
/// // Station W1AW asks to link its module B to module C of the reflector.
/// let station = "127.0.0.1:40000".parse()?;
/// let outcome = endpoint
///     .handle_inbound(b"W1AW    BC\0", station, Instant::now())
///     .await?;
/// let answer = Transmit {
///     dst: station,
///     payload: b"W1AW    BCACK\0".to_vec(),
/// };
/// assert_eq!(outcome.datagrams, [answer]);
/// assert_eq!(endpoint.client_count().await, 1);
/// # Ok(())
/// # }
/// ```
pub struct ProtocolEndpoint {
    protocol: ProtocolKind,
    config: ReflectorConfig,
    authorizer: Arc<dyn ClientAuthorizer>,
    clients: ClientPool,
    /// Held during a change of the clients or the streams, so that datagrams,
    /// the time and voice of other protocols take effect one after the other.
    state: Mutex<EndpointState>,
    /// Connects the endpoints of a reflector that forwards between protocols.
    voice_bus: Option<broadcast::Sender<CrossProtocolEvent>>,
    /// Takes the events of [`Self::run`].
    events: Option<broadcast::Sender<ReflectorEvent>>,
    /// Held while [`Self::run`] is active.
    driver: Mutex<()>,
}

#[derive(Debug, Default)]
struct EndpointState {
    streams: ActiveStreams,
    last_keepalive: Option<Instant>,
}

impl std::fmt::Debug for ProtocolEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtocolEndpoint")
            .field("protocol", &self.protocol)
            .finish_non_exhaustive()
    }
}

impl ProtocolEndpoint {
    /// Makes an endpoint for the stations that speak `protocol`.
    ///
    /// It uses the callsign, the modules, the limits and the times of `config`.
    /// The addresses, the enabled protocols and the forwarding between them
    /// concern a [`Reflector`](crate::Reflector) only.
    #[must_use]
    pub fn new(
        protocol: ProtocolKind,
        config: ReflectorConfig,
        authorizer: Arc<dyn ClientAuthorizer>,
    ) -> Self {
        Self {
            protocol,
            config,
            authorizer,
            clients: ClientPool::new(),
            state: Mutex::new(EndpointState::default()),
            voice_bus: None,
            events: None,
            driver: Mutex::new(()),
        }
    }

    /// Exchanges voice with the other endpoints that have the same bus.
    #[must_use]
    pub(crate) fn with_voice_bus(mut self, bus: broadcast::Sender<CrossProtocolEvent>) -> Self {
        self.voice_bus = Some(bus);
        self
    }

    /// Passes the events of [`Self::run`] on.
    #[must_use]
    pub(crate) fn with_events(mut self, events: broadcast::Sender<ReflectorEvent>) -> Self {
        self.events = Some(events);
        self
    }

    /// Protocol of the stations.
    #[must_use]
    pub const fn protocol(&self) -> ProtocolKind {
        self.protocol
    }

    /// The clients as they are now, in no particular order.
    pub async fn clients_snapshot(&self) -> Vec<ClientSnapshot> {
        self.clients.sweep_snapshot().await
    }

    /// Number of clients, including `DPlus` clients between their two link
    /// packets.
    pub async fn client_count(&self) -> usize {
        self.clients.len().await
    }

    /// Takes a datagram that `peer` sent.
    ///
    /// The caller sends [`EndpointOutcome::datagrams`], and the packets of each
    /// [`VoiceRoute`] to the members of its module. A datagram of a station that
    /// is no client has no effect unless it asks for a link.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] for a datagram of a client that has the length of a packet
    /// and is none. One of any other length is ignored, but shows that the client
    /// is there.
    ///
    /// # Cancellation
    ///
    /// A dropped future has changed nothing, or has changed the client
    /// completely and its answers are lost. Concurrent calls take effect one
    /// after the other.
    pub async fn handle_inbound(
        &self,
        bytes: &[u8],
        peer: SocketAddr,
        now: Instant,
    ) -> Result<EndpointOutcome, DecodeError> {
        let mut state = self.state.lock().await;
        self.process(&mut state.streams, bytes, peer, now).await
    }

    async fn process(
        &self,
        streams: &mut ActiveStreams,
        bytes: &[u8],
        peer: SocketAddr,
        now: Instant,
    ) -> Result<EndpointOutcome, DecodeError> {
        let decoded = Packet::decode(self.protocol, bytes, &mut NullSink);
        let opens_session = matches!(decoded, Ok(Packet::Link1 | Packet::Link { .. }));
        if !opens_session && !self.clients.contains(&peer).await {
            tracing::debug!(
                protocol = %self.protocol,
                %peer,
                "dropped a datagram of a station that is not linked"
            );
            return Ok(EndpointOutcome::default());
        }
        let packet = match decoded {
            Ok(packet) => packet,
            Err(DecodeError::UnknownPacket { length }) => {
                tracing::debug!(
                    protocol = %self.protocol,
                    %peer,
                    length,
                    "ignored a datagram that is no packet of the protocol"
                );
                self.clients.record_last_heard(&peer, now).await;
                return Ok(EndpointOutcome::default());
            }
            Err(error) => return Err(error),
        };
        let module = match packet {
            Packet::Link {
                reflector_module, ..
            } => reflector_module,
            _ => self.config.default_module(),
        };
        let access = match self.admit(&packet, module, peer).await {
            Ok(access) => access,
            Err(reason) => return Ok(self.refuse(streams, &packet, peer, reason).await),
        };
        if let Packet::Voice(voice) = packet
            && self.clients.access_of(&peer).await == Some(AccessPolicy::ReadOnly)
        {
            self.clients.record_last_heard(&peer, now).await;
            return Ok(EndpointOutcome {
                events: vec![ServerEvent::VoiceFromReadOnlyDropped {
                    peer,
                    stream_id: voice.stream_id(),
                }],
                ..EndpointOutcome::default()
            });
        }
        let (mut outcome, linked) = self.drive_session(packet, peer, now, module, access).await;
        if let Packet::Voice(voice) = packet {
            self.route_voice(streams, &mut outcome, &voice, bytes, peer, now)
                .await;
        }
        if let Some(module) = linked {
            let running = streams.header_for(self.source(peer), module);
            let running = running
                .into_iter()
                .map(|payload| Transmit { dst: peer, payload });
            outcome.datagrams.extend(running);
        }
        let ends_a_link = outcome
            .events
            .iter()
            .any(|event| matches!(event, ServerEvent::ClientUnlinked { .. }));
        if ends_a_link {
            let mut ended = self.end_stream_of(streams, peer, VoiceEndReason::LinkEnded);
            ended.extend(outcome);
            outcome = ended;
        }
        Ok(outcome)
    }

    /// Ends the stream of a station, if it has a module.
    fn end_stream_of(
        &self,
        streams: &mut ActiveStreams,
        peer: SocketAddr,
        reason: VoiceEndReason,
    ) -> EndpointOutcome {
        streams
            .release(self.source(peer))
            .map(|stream| self.end_stream(&stream, reason))
            .unwrap_or_default()
    }

    /// What follows when a stream has lost its module: the members get the end
    /// that its station has not sent. The endpoint of its protocol also reports
    /// it, and tells the others.
    fn end_stream(&self, stream: &LostStream, reason: VoiceEndReason) -> EndpointOutcome {
        let end = stream.end();
        let mut outcome = EndpointOutcome {
            voice: vec![VoiceRoute {
                module: stream.module,
                talker: stream.source.peer,
                stream_id: end.stream_id(),
                packets: transcode_voice(self.protocol, &stream.header, &end),
            }],
            ..EndpointOutcome::default()
        };
        if stream.source.protocol == self.protocol {
            outcome.events.push(stream.ended(reason));
            self.tell_others(CrossProtocolEvent {
                source: stream.source,
                module: stream.module,
                header: stream.header,
                voice: end,
            });
        }
        outcome
    }

    /// Passes voice of a client to the endpoints of the other protocols.
    fn tell_others(&self, event: CrossProtocolEvent) {
        if let Some(bus) = &self.voice_bus {
            // Fails if no other endpoint listens.
            drop(bus.send(event));
        }
    }

    /// The station at `peer` as the source of a stream.
    const fn source(&self, peer: SocketAddr) -> StreamSource {
        StreamSource {
            protocol: self.protocol,
            peer,
        }
    }

    /// Checks whether the reflector takes a request, which is for `module`.
    ///
    /// Returns the access of a station that asks for a link and names itself,
    /// and `None` for every packet that needs no decision of the authorizer.
    async fn admit(
        &self,
        packet: &Packet,
        module: Module,
        peer: SocketAddr,
    ) -> Result<Option<AccessPolicy>, RejectReason> {
        let callsign = match packet {
            Packet::Link1 => {
                self.check_client_limit(peer).await?;
                return Ok(None);
            }
            Packet::Link2 { callsign } => *callsign,
            Packet::Link { station, .. } => station.callsign.into(),
            _ => return Ok(None),
        };
        if !self.config.modules().contains(&module) {
            return Err(RejectReason::UnknownModule);
        }
        let access = self.authorizer.authorize(&LinkAttempt {
            protocol: self.protocol,
            callsign,
            peer,
            module,
        })?;
        // A member that repeats its request takes no further place.
        if self.clients.module_of(&peer).await != Some(module) {
            self.check_client_limit(peer).await?;
            let members = self.clients.members_of_module(module).await.len();
            if members >= self.config.max_clients_per_module() {
                return Err(RejectReason::MaxClients);
            }
        }
        Ok(Some(access))
    }

    /// Refuses a station that is no client yet if there are enough of them.
    async fn check_client_limit(&self, peer: SocketAddr) -> Result<(), RejectReason> {
        if !self.clients.contains(&peer).await
            && self.clients.len().await >= self.config.max_total_clients()
        {
            return Err(RejectReason::Busy);
        }
        Ok(())
    }

    /// Refuses a request. The station is no client afterwards.
    async fn refuse(
        &self,
        streams: &mut ActiveStreams,
        request: &Packet,
        peer: SocketAddr,
        reason: RejectReason,
    ) -> EndpointOutcome {
        let mut outcome = self.remove(streams, peer, UnlinkReason::Refused).await;
        let (callsign, module) = match *request {
            Packet::Link2 { callsign } => (Some(callsign), None),
            Packet::Link {
                station,
                reflector_module,
                ..
            } => (Some(station.callsign.into()), Some(reflector_module)),
            _ => (None, None),
        };
        outcome.events.push(ServerEvent::ClientRejected {
            peer,
            callsign,
            module,
            reason,
        });
        let answer = refusal(request).map(|payload| Transmit { dst: peer, payload });
        outcome.datagrams.extend(answer);
        outcome
    }

    /// Removes a client, and ends its stream and its link.
    async fn remove(
        &self,
        streams: &mut ActiveStreams,
        peer: SocketAddr,
        reason: UnlinkReason,
    ) -> EndpointOutcome {
        let client = self.clients.remove(&peer).await;
        let mut outcome = self.end_stream_of(streams, peer, VoiceEndReason::LinkEnded);
        // A DPlus station between its two requests has no link that could end.
        let link = client.and_then(|client| {
            Some(ServerEvent::ClientUnlinked {
                peer,
                callsign: client.session.client_callsign()?,
                module: client.module()?,
                reason,
            })
        });
        outcome.events.extend(link);
        outcome
    }

    /// Gives a packet to the session of its client and collects the results.
    ///
    /// A new client is for `module`. It may only listen until the session
    /// reports the link, and has `access` from then on. A client that unlinks is
    /// gone afterwards.
    ///
    /// Returns also the module of a client whose link request was accepted, be
    /// it the first or a repeated one.
    async fn drive_session(
        &self,
        packet: Packet,
        peer: SocketAddr,
        now: Instant,
        module: Module,
        access: Option<AccessPolicy>,
    ) -> (EndpointOutcome, Option<Module>) {
        let new_client = || {
            ClientHandle::new(
                self.protocol,
                peer,
                module,
                AccessPolicy::ReadOnly,
                self.config.tx_rate_limit_frames_per_sec(),
                now,
            )
        };
        self.clients
            .get_or_update(peer, new_client, |client| {
                let is_member = client.module().is_some();
                client.session.handle_packet(now, packet);
                client.last_heard = client.last_heard.max(now);
                let mut outcome = EndpointOutcome::default();
                let mut linked = None;
                while let Some(reply) = client.session.pop_transmit() {
                    outcome.datagrams.push(reply);
                }
                while let Some(event) = client.session.pop_event() {
                    if let ServerEvent::ClientLinked { module, .. } = event {
                        linked = Some(module);
                        client.access = access.unwrap_or(client.access);
                        // Without the end of an earlier link, that one goes on.
                        if is_member && outcome.events.is_empty() {
                            continue;
                        }
                    }
                    outcome.events.push(event);
                }
                (outcome, linked)
            })
            .await
    }

    /// Finds out who gets the voice of a client, and tells the other endpoints.
    ///
    /// `received` is the voice in the datagram `bytes`. Of the events, those
    /// about a stream that has the module stay. The start of another stream
    /// becomes [`ServerEvent::ClientStreamUnheard`], and is reported when the
    /// stream gets the module.
    async fn route_voice(
        &self,
        streams: &mut ActiveStreams,
        outcome: &mut EndpointOutcome,
        received: &VoicePacket,
        bytes: &[u8],
        peer: SocketAddr,
        now: Instant,
    ) {
        let Some(module) = self.clients.module_of(&peer).await else {
            return;
        };
        let source = self.source(peer);
        let mut events = std::mem::take(&mut outcome.events);
        let is_new = matches!(
            events.first(),
            Some(ServerEvent::ClientStreamStarted { .. })
        );
        if !is_new && let Some(start) = self.late_start(streams, module, received, peer).await {
            events.insert(0, start);
        }
        let mut followed = None;
        // The first DCS datagram of a stream starts it and has a frame.
        for event in events {
            let Some(voice) = reported_voice(&event, received) else {
                outcome.events.push(event);
                continue;
            };
            if matches!(voice, VoicePacket::Header { .. }) {
                // The end of an earlier stream got lost.
                outcome.extend(self.end_stream_of(streams, peer, VoiceEndReason::Inactivity));
            }
            if let Some(stream) = streams.follow(module, source, &voice, now) {
                followed = Some(stream);
                outcome.events.push(event);
                self.tell_others(CrossProtocolEvent {
                    source,
                    module,
                    header: stream.header,
                    voice,
                });
            } else if let ServerEvent::ClientStreamStarted {
                stream_id, header, ..
            } = event
            {
                outcome.events.push(ServerEvent::ClientStreamUnheard {
                    peer,
                    module,
                    stream_id,
                    header,
                });
            }
        }
        outcome.voice.extend(followed.map(|stream| {
            let copies = match received {
                VoicePacket::Header { .. } => HEADER_COPIES,
                VoicePacket::Frame { .. } | VoicePacket::End { .. } => 1,
            };
            let mut packets = vec![bytes.to_vec(); copies];
            packets.extend(stream.repeated_header(self.protocol));
            VoiceRoute {
                module,
                talker: peer,
                stream_id: received.stream_id(),
                packets,
            }
        }));
    }

    /// The start of a stream that runs without having the module, if the module
    /// is free now and `received` has the header.
    ///
    /// Another station had the module when the stream began, or the stream was
    /// silent for too long and lost it. `xlxd` tries with each header as well
    /// (`xlxd/src/cdcsprotocol.cpp:85` and `:205-229`). The header of a stream
    /// that the session ignores, because the station sends two at a time, does
    /// not count.
    async fn late_start(
        &self,
        streams: &ActiveStreams,
        module: Module,
        received: &VoicePacket,
        peer: SocketAddr,
    ) -> Option<ServerEvent> {
        let header = received.header()?;
        let stream_id = received.stream_id();
        if !streams.is_free(module) || self.clients.stream_of(&peer).await != Some(stream_id) {
            return None;
        }
        Some(ServerEvent::ClientStreamStarted {
            peer,
            module,
            stream_id,
            header,
        })
    }

    /// Ends stalled streams, removes silent clients, and returns the keepalives
    /// that are due.
    ///
    /// The first call returns a keepalive for every linked client, a later one
    /// again when [`ReflectorConfig::keepalive_interval`] has passed.
    ///
    /// The caller calls again before the shortest of these times has passed:
    /// [`ReflectorConfig::keepalive_interval`],
    /// [`ReflectorConfig::keepalive_inactivity_timeout`],
    /// [`ReflectorConfig::voice_inactivity_timeout`].
    ///
    /// # Cancellation
    ///
    /// A dropped future can have ended streams and removed clients. What follows
    /// from that is lost.
    pub async fn handle_tick(&self, now: Instant) -> EndpointOutcome {
        let mut state = self.state.lock().await;
        let mut outcome = EndpointOutcome::default();
        let voice_timeout = self.config.voice_inactivity_timeout();
        for stream in state.streams.expire(now, voice_timeout) {
            outcome.extend(self.end_stream(&stream, VoiceEndReason::Inactivity));
        }
        for client in self.clients.sweep_snapshot().await {
            let silence = now.saturating_duration_since(client.last_heard);
            if silence >= self.config.keepalive_inactivity_timeout() {
                let ended = self
                    .remove(&mut state.streams, client.peer, UnlinkReason::Silent)
                    .await;
                outcome.extend(ended);
            }
        }
        let due = state.last_keepalive.is_none_or(|sent| {
            now.saturating_duration_since(sent) >= self.config.keepalive_interval()
        });
        if !due {
            return outcome;
        }
        state.last_keepalive = Some(now);
        drop(state);
        for client in self.clients.sweep_snapshot().await {
            if let Some(payload) = keepalive(self.protocol, self.config.callsign(), &client) {
                let dst = client.peer;
                outcome.datagrams.push(Transmit { dst, payload });
            }
        }
        outcome
    }

    /// Serves the stations on `socket` until `shutdown` has the value `true` or
    /// its sender is dropped.
    ///
    /// Answers each datagram, forwards voice to the other members of the module
    /// and calls [`Self::handle_tick`] in time, but not more often than every
    /// 100 ms. The time is that of tokio's clock, which a test can pause.
    ///
    /// The events go to the log, except for those about a single datagram. So do
    /// damaged packets and failed sends. A send fails after two seconds at the
    /// latest, and a client is removed when five in a row have failed. A send
    /// that succeeds does not mean that the datagram arrived.
    ///
    /// # Errors
    ///
    /// - [`ReflectorError::AlreadyRunning`] while another call serves this
    ///   endpoint.
    /// - [`ReflectorError::DeadlineOverflow`] if the configured times are too
    ///   long for the clock.
    /// - [`ReflectorError::Receive`] if the socket fails. A station that has
    ///   closed its port is no such failure: it is removed when it has been
    ///   silent for too long.
    ///
    /// # Cancellation
    ///
    /// `shutdown` takes effect when everything for the current datagram has been
    /// sent. A dropped future can have sent it to some of the members only. The
    /// endpoint keeps its clients and streams, and another call goes on with
    /// them.
    pub async fn run(
        &self,
        socket: &UdpSocket,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ReflectorError> {
        let _driver = self
            .driver
            .try_lock()
            .map_err(|_| ReflectorError::AlreadyRunning)?;
        if *shutdown.borrow() {
            return Ok(());
        }
        let mut foreign_voice = self.voice_bus.as_ref().map(broadcast::Sender::subscribe);
        let period = sweep_period(&self.config);
        let first_sweep = tokio::time::Instant::now()
            .checked_add(period)
            .ok_or(ReflectorError::DeadlineOverflow(period))?;
        let mut sweep = tokio::time::interval_at(first_sweep, period);
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut buffer = vec![0; 65_536];
        loop {
            tokio::select! {
                // The time comes before the socket: a flood of datagrams must
                // not keep silent clients linked.
                biased;
                change = shutdown.changed() => {
                    if change.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
                _ = sweep.tick() => {
                    let outcome = self.handle_tick(now()).await;
                    self.carry_out(socket, outcome, now()).await;
                }
                received = socket.recv_from(&mut buffer) => match received {
                    Ok((length, peer)) => {
                        let datagram = buffer.get(..length).unwrap_or_default();
                        self.serve_datagram(socket, datagram, peer, now()).await;
                    }
                    Err(error) if is_datagram_error(&error) => {
                        tracing::debug!(protocol = %self.protocol, %error, "lost a datagram");
                    }
                    Err(source) => {
                        let protocol = self.protocol;
                        return Err(ReflectorError::Receive { protocol, source });
                    }
                },
                event = next_event(&mut foreign_voice) => match event {
                    Ok(event) => {
                        self.serve_foreign_voice(socket, &event, now()).await;
                    }
                    Err(RecvError::Lagged(skipped)) => tracing::warn!(
                        protocol = %self.protocol,
                        skipped,
                        "lost voice of the other protocols"
                    ),
                    Err(RecvError::Closed) => foreign_voice = None,
                },
            }
        }
    }

    /// Handles a datagram and sends what follows from it.
    async fn serve_datagram(
        &self,
        socket: &UdpSocket,
        datagram: &[u8],
        peer: SocketAddr,
        now: Instant,
    ) {
        match self.handle_inbound(datagram, peer, now).await {
            Ok(outcome) => self.carry_out(socket, outcome, now).await,
            Err(error) => {
                tracing::warn!(protocol = %self.protocol, %peer, %error, "dropped a damaged packet");
            }
        }
    }

    /// Sends voice of another protocol to the members of its module.
    async fn serve_foreign_voice(
        &self,
        socket: &UdpSocket,
        event: &CrossProtocolEvent,
        now: Instant,
    ) {
        let CrossProtocolEvent {
            source,
            module,
            header,
            voice,
        } = *event;
        if source.protocol == self.protocol {
            return;
        }
        let mut parts = vec![voice];
        let mut state = self.state.lock().await;
        if matches!(voice, VoicePacket::Frame { .. }) && state.streams.is_free(module) {
            // Its header came while another station had the module here.
            let stream_id = voice.stream_id();
            parts.insert(0, VoicePacket::Header { stream_id, header });
        }
        let mut packets = Vec::new();
        for part in parts {
            if let Some(stream) = state.streams.follow(module, source, &part, now) {
                packets.extend(transcode_voice(self.protocol, &stream.header, &part));
                packets.extend(stream.repeated_header(self.protocol));
            }
        }
        drop(state);
        let outcome = EndpointOutcome {
            voice: vec![VoiceRoute {
                module,
                talker: source.peer,
                stream_id: voice.stream_id(),
                packets,
            }],
            ..EndpointOutcome::default()
        };
        self.carry_out(socket, outcome, now).await;
    }

    /// Reports the events of an outcome, and sends its datagrams and its voice.
    ///
    /// A client to whom the fifth send in a row fails is removed. What follows
    /// from that is carried out as well.
    async fn carry_out(&self, socket: &UdpSocket, outcome: EndpointOutcome, now: Instant) {
        let mut outcomes = vec![outcome];
        while let Some(outcome) = outcomes.pop() {
            report(self.protocol, outcome.events, self.events.as_ref());
            outcomes.extend(self.send_all(socket, &outcome.datagrams).await);
            for route in &outcome.voice {
                outcomes.extend(self.fan_out(socket, route, now).await);
            }
        }
    }

    /// Sends voice to its members. Returns what follows from the removal of
    /// clients.
    async fn fan_out(
        &self,
        socket: &UdpSocket,
        route: &VoiceRoute,
        now: Instant,
    ) -> Vec<EndpointOutcome> {
        let mut removals = Vec::new();
        for packet in &route.packets {
            let report = fan_out_voice(
                socket,
                &self.clients,
                route.talker,
                route.module,
                packet,
                now,
            )
            .await;
            for failure in report.failures {
                tracing::warn!(peer = %failure.peer, error = %failure.error, "voice was not sent");
            }
            for peer in report.evicted {
                removals.push(self.evict_unreachable(peer).await);
            }
        }
        removals
    }

    /// Sends answers or keepalives. Returns what follows from the removal of
    /// clients.
    async fn send_all(&self, socket: &UdpSocket, datagrams: &[Transmit]) -> Vec<EndpointOutcome> {
        let mut removals = Vec::new();
        for Transmit { dst, payload } in datagrams {
            match send_datagram(socket, payload, *dst).await {
                Ok(()) => self.clients.record_send_success(dst).await,
                Err(error) => {
                    tracing::warn!(peer = %dst, %error, "answer was not sent");
                    if let UnhealthyOutcome::ShouldEvict { .. } =
                        self.clients.mark_unhealthy(dst).await
                    {
                        removals.push(self.evict_unreachable(*dst).await);
                    }
                }
            }
        }
        removals
    }

    async fn evict_unreachable(&self, peer: SocketAddr) -> EndpointOutcome {
        let mut state = self.state.lock().await;
        self.remove(&mut state.streams, peer, UnlinkReason::Unreachable)
            .await
    }
}

/// The present time, by the clock that also ends the waits here.
fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}

/// Time between two calls of [`ProtocolEndpoint::handle_tick`], short enough
/// for every time in `config`.
fn sweep_period(config: &ReflectorConfig) -> Duration {
    config
        .keepalive_interval()
        .min(config.keepalive_inactivity_timeout())
        .min(config.voice_inactivity_timeout())
        .max(MIN_SWEEP_PERIOD)
}

/// Waits for voice of another protocol, for ever if there is no bus.
async fn next_event(
    bus: &mut Option<broadcast::Receiver<CrossProtocolEvent>>,
) -> Result<CrossProtocolEvent, RecvError> {
    match bus {
        Some(bus) => bus.recv().await,
        None => std::future::pending().await,
    }
}
