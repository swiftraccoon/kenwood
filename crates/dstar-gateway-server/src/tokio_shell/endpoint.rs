//! One protocol of a reflector.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway_core::codec::{DecodeError, Packet};
use dstar_gateway_core::session::server::{RejectReason, ServerEvent};
use dstar_gateway_core::types::{Module, ProtocolKind, StreamId};
use dstar_gateway_core::{NullSink, is_datagram_error};
use tokio::net::UdpSocket;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex, broadcast, watch};

use super::fanout::{fan_out_voice, send_datagram};
use super::streams::{ActiveStreams, StreamSource};
use super::transcode::{CrossProtocolEvent, received_voice, transcode_voice};
use super::wire::{keepalive, refusal};
use crate::client_pool::{ClientHandle, ClientPool, ClientSnapshot, TokenBucket, UnhealthyOutcome};
use crate::reflector::{AccessPolicy, ClientAuthorizer, LinkAttempt, ReflectorConfig};

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;

/// Shortest time between two calls of [`ProtocolEndpoint::handle_tick`] by
/// [`ProtocolEndpoint::run`].
const MIN_SWEEP_PERIOD: Duration = Duration::from_millis(100);

/// What follows from a datagram of a station.
#[derive(Debug, Clone, Default)]
pub struct EndpointOutcome {
    /// Answers to send, each with its destination.
    pub replies: Vec<(Vec<u8>, SocketAddr)>,
    /// What happened because of the datagram, and then which clients were
    /// removed since the last outcome.
    pub events: Vec<ServerEvent>,
    /// Who gets the datagram itself. `None` if it is no voice, or voice that
    /// nobody gets, because another station has the module or because the
    /// stream has not started.
    pub voice_route: Option<VoiceRoute>,
}

/// Who gets a voice datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceRoute {
    /// Module whose other members get the datagram as it was received.
    pub module: Module,
    /// Stream that the datagram belongs to.
    pub stream_id: StreamId,
    /// Header packet that the same members get after the datagram, for those
    /// who linked during the stream. It comes after 20 frames and then after
    /// every 21. `DCS` has none, because each of its voice packets contains the
    /// header.
    pub repeated_header: Option<Vec<u8>>,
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
    /// Receiving from the UDP socket failed.
    #[error("UDP receive failed: {0}")]
    Receive(#[source] std::io::Error),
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
/// be reached. To change its callsign or module it has to unlink first.
///
/// Each module carries one stream at a time. The station that starts first has
/// the module until its stream ends or stalls.
///
/// A [`Reflector`](crate::Reflector) has an endpoint for each protocol. A
/// program uses one directly if it needs every event, or if its packets do not
/// come from a UDP socket: [`Self::handle_inbound`] takes a datagram and
/// returns the answers, the events and who gets the voice, and
/// [`Self::handle_tick`] returns the keepalives. Neither does I/O or reads a
/// clock.
///
/// ```
/// use std::sync::Arc;
/// use std::time::Instant;
///
/// use dstar_gateway_core::{Module, ProtocolKind};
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
/// assert_eq!(outcome.replies, [(b"W1AW    BCACK\0".to_vec(), station)]);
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
    /// Held while [`Self::run`] is active.
    driver: Mutex<()>,
}

#[derive(Debug, Default)]
struct EndpointState {
    streams: ActiveStreams,
    /// Removed clients that no outcome has reported yet.
    evictions: Vec<ServerEvent>,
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
            driver: Mutex::new(()),
        }
    }

    /// Exchanges voice with the other endpoints that have the same bus.
    #[must_use]
    pub(crate) fn with_voice_bus(mut self, bus: broadcast::Sender<CrossProtocolEvent>) -> Self {
        self.voice_bus = Some(bus);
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
    /// The caller sends [`EndpointOutcome::replies`] and forwards the datagram
    /// as [`EndpointOutcome::voice_route`] says. A datagram of a station that is
    /// no client has no effect unless it asks for a link.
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
        let mut outcome = self.process(&mut state.streams, bytes, peer, now).await?;
        outcome.events.append(&mut state.evictions);
        drop(state);
        Ok(outcome)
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
            Err(reason) => return Ok(self.refuse(&packet, peer, reason).await),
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
        let mut outcome = self.drive_session(packet, peer, now, module, access).await;
        self.route_voice(streams, &mut outcome, peer, now).await;
        Ok(outcome)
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
        request: &Packet,
        peer: SocketAddr,
        reason: RejectReason,
    ) -> EndpointOutcome {
        tracing::info!(protocol = %self.protocol, %peer, ?request, ?reason, "refused a link");
        drop(self.clients.remove(&peer).await);
        EndpointOutcome {
            replies: refusal(request)
                .map(|packet| (packet, peer))
                .into_iter()
                .collect(),
            events: vec![ServerEvent::ClientRejected { peer, reason }],
            voice_route: None,
        }
    }

    /// Gives a packet to the session of its client and collects the results.
    ///
    /// A new client is for `module`. It may only listen until the session
    /// reports the link, and has `access` from then on. A client that unlinks is
    /// gone afterwards.
    async fn drive_session(
        &self,
        packet: Packet,
        peer: SocketAddr,
        now: Instant,
        module: Module,
        access: Option<AccessPolicy>,
    ) -> EndpointOutcome {
        let new_client = || {
            let budget = TokenBucket::from_rate(self.config.tx_rate_limit_frames_per_sec(), now);
            ClientHandle::new(self.protocol, peer, module, AccessPolicy::ReadOnly, now)
                .with_tx_budget(budget)
        };
        self.clients
            .get_or_update(peer, new_client, |client| {
                client.session.handle_packet(now, packet);
                client.last_heard = client.last_heard.max(now);
                let mut outcome = EndpointOutcome::default();
                while let Some(reply) = client.session.pop_transmit() {
                    outcome.replies.push((reply.payload, reply.dst));
                }
                while let Some(event) = client.session.pop_event() {
                    if let ServerEvent::ClientLinked { module, .. } = event {
                        client.module = Some(module);
                        client.access = access.unwrap_or(client.access);
                    }
                    outcome.events.push(event);
                }
                outcome
            })
            .await
    }

    /// Finds out who gets the voice of a client, and tells the other endpoints.
    async fn route_voice(
        &self,
        streams: &mut ActiveStreams,
        outcome: &mut EndpointOutcome,
        peer: SocketAddr,
        now: Instant,
    ) {
        let Some(module) = self.clients.module_of(&peer).await else {
            return;
        };
        let source = StreamSource {
            protocol: self.protocol,
            peer,
        };
        for voice in outcome.events.iter().filter_map(received_voice) {
            let Some(stream) = streams.follow(module, source, &voice, now) else {
                continue;
            };
            let stream_id = voice.stream_id();
            outcome.voice_route = Some(VoiceRoute {
                module,
                stream_id,
                repeated_header: stream.repeated_header(self.protocol),
            });
            if let Some(bus) = &self.voice_bus {
                // Fails if no other endpoint listens.
                drop(bus.send(CrossProtocolEvent {
                    source,
                    module,
                    voice,
                }));
            }
        }
    }

    /// Removes silent clients, gives up on stalled streams, and returns the
    /// keepalives that are due, each with its destination.
    ///
    /// The first call returns a keepalive for every linked client, a later one
    /// again when [`ReflectorConfig::keepalive_interval`] has passed. The next
    /// outcome of [`Self::handle_inbound`] names the clients that were removed.
    ///
    /// The caller calls again before the shortest of these times has passed:
    /// [`ReflectorConfig::keepalive_interval`],
    /// [`ReflectorConfig::keepalive_inactivity_timeout`],
    /// [`ReflectorConfig::voice_inactivity_timeout`].
    pub async fn handle_tick(&self, now: Instant) -> Vec<(Vec<u8>, SocketAddr)> {
        let mut state = self.state.lock().await;
        for client in self.clients.sweep_snapshot().await {
            let silence = now.saturating_duration_since(client.last_heard);
            if silence >= self.config.keepalive_inactivity_timeout() {
                self.evict(&mut state, client.peer, "it was silent for too long")
                    .await;
            }
        }
        state
            .streams
            .expire(now, self.config.voice_inactivity_timeout());
        let due = state.last_keepalive.is_none_or(|sent| {
            now.saturating_duration_since(sent) >= self.config.keepalive_interval()
        });
        if !due {
            return Vec::new();
        }
        state.last_keepalive = Some(now);
        drop(state);
        let clients = self.clients.sweep_snapshot().await;
        clients
            .iter()
            .filter_map(|client| {
                let packet = keepalive(self.protocol, self.config.callsign(), client)?;
                Some((packet, client.peer))
            })
            .collect()
    }

    /// Removes a client. The next outcome reports it.
    async fn evict(&self, state: &mut EndpointState, peer: SocketAddr, reason: &str) {
        tracing::info!(protocol = %self.protocol, %peer, reason, "evicted a client");
        drop(self.clients.remove(&peer).await);
        state.evictions.push(ServerEvent::ClientEvicted {
            peer,
            reason: reason.to_owned(),
        });
    }

    /// Serves the stations on `socket` until `shutdown` has the value `true` or
    /// its sender is dropped.
    ///
    /// Answers each datagram, forwards voice to the other members of the module
    /// and calls [`Self::handle_tick`] in time, but not more often than every
    /// 100 ms. The events are dropped.
    ///
    /// Damaged packets and failed sends go to the log. A send fails after two
    /// seconds at the latest, and a client is removed when five in a row have
    /// failed. A send that succeeds does not mean that the datagram arrived.
    ///
    /// # Errors
    ///
    /// - [`ReflectorError::AlreadyRunning`] while another call serves this
    ///   endpoint.
    /// - [`ReflectorError::DeadlineOverflow`] if the configured times are too
    ///   long for the clock.
    /// - [`ReflectorError::Receive`] if the socket fails.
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
                    let keepalives = self.handle_tick(Instant::now()).await;
                    self.send_all(socket, &keepalives).await;
                }
                received = socket.recv_from(&mut buffer) => {
                    let (length, peer) = match received {
                        Ok(received) => received,
                        Err(error) if is_datagram_error(&error) => {
                            tracing::debug!(protocol = %self.protocol, %error, "lost a datagram");
                            continue;
                        }
                        Err(error) => return Err(ReflectorError::Receive(error)),
                    };
                    let datagram = buffer.get(..length).unwrap_or_default();
                    self.serve_datagram(socket, datagram, peer, Instant::now()).await;
                }
                event = next_event(&mut foreign_voice) => match event {
                    Ok(event) => {
                        self.serve_foreign_voice(socket, &event, Instant::now()).await;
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
        let outcome = match self.handle_inbound(datagram, peer, now).await {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::warn!(protocol = %self.protocol, %peer, %error, "dropped a damaged packet");
                return;
            }
        };
        self.send_all(socket, &outcome.replies).await;
        if let Some(route) = outcome.voice_route {
            self.fan_out(socket, peer, route.module, datagram).await;
            if let Some(header) = route.repeated_header {
                self.fan_out(socket, peer, route.module, &header).await;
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
            voice,
        } = event;
        if source.protocol == self.protocol {
            return;
        }
        let mut state = self.state.lock().await;
        let stream = state.streams.follow(*module, *source, voice, now);
        drop(state);
        let Some(stream) = stream else {
            return;
        };
        let packets = [
            transcode_voice(self.protocol, &stream.header, voice),
            stream.repeated_header(self.protocol),
        ];
        for packet in packets.into_iter().flatten() {
            self.fan_out(socket, source.peer, *module, &packet).await;
        }
    }

    /// Sends a datagram to the members of a module except the one at `from`.
    async fn fan_out(&self, socket: &UdpSocket, from: SocketAddr, module: Module, datagram: &[u8]) {
        let report = fan_out_voice(socket, &self.clients, from, module, datagram).await;
        for failure in report.failures {
            tracing::warn!(peer = %failure.peer, error = %failure.error, "voice was not sent");
        }
        for peer in report.evicted {
            self.evict_unreachable(peer).await;
        }
    }

    /// Sends answers or keepalives, each to its own destination.
    async fn send_all(&self, socket: &UdpSocket, packets: &[(Vec<u8>, SocketAddr)]) {
        for (packet, peer) in packets {
            match send_datagram(socket, packet, *peer).await {
                Ok(()) => self.clients.record_send_success(peer).await,
                Err(error) => {
                    tracing::warn!(%peer, %error, "answer was not sent");
                    if let UnhealthyOutcome::ShouldEvict { .. } =
                        self.clients.mark_unhealthy(peer).await
                    {
                        self.evict_unreachable(*peer).await;
                    }
                }
            }
        }
    }

    async fn evict_unreachable(&self, peer: SocketAddr) {
        let mut state = self.state.lock().await;
        self.evict(&mut state, peer, "too many sends to it failed in a row")
            .await;
    }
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
