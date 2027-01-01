//! The session of a station with a reflector, for all protocols.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::codec::{Link2Result, Packet, Poll, StreamEncoder, VoicePacket, dcs, dextra, dplus};
use crate::diagnostic::Diagnostic;
use crate::header::DstarHeader;
use crate::hosts::HostDirectory;
use crate::session::driver::Transmit;
use crate::session::stream::{Opening, ReceivedStream};
use crate::types::{Callsign, FrameSequence, Module, ProtocolKind, RepeaterIdentity, StreamId};
use crate::voice::VoiceFrame;

use super::config::{ClientProtocol, SessionConfig};
use super::error::{StateError, StateOperation};
use super::event::{DisconnectReason, Event, VoiceEndReason};
use super::state::ClientStateKind;

/// Time that a reflector has to confirm the end of a link.
///
/// This is a choice of this crate.
const UNLINK_TIMEOUT: Duration = Duration::from_secs(2);

/// Time after which a request without an answer is sent again. Every further
/// wait is twice as long as the one before.
///
/// `ircDDBGateway/Common/DPlusHandler.cpp:812-833` (`m_tryTimer`,
/// `calcBackoff`), and `DCSHandler.cpp:775-783` for the end of a link.
const FIRST_WAIT: Duration = Duration::from_secs(1);

/// Client session that checks its state at run time.
///
/// It takes the protocol as a value. [`Session`](super::Session) has the
/// protocol and the state in its type and forwards to this one, so that most
/// mistakes do not compile.
///
/// [`Driver`](crate::Driver) describes the loop that drives a session; its
/// methods have the names [`handle_input`](Self::handle_input),
/// [`handle_timeout`](Self::handle_timeout),
/// [`pop_transmit`](Self::pop_transmit), [`pop_event`](Self::pop_event) and
/// [`next_deadline`](Self::next_deadline) here.
///
/// ```
/// use std::time::Instant;
///
/// use dstar_gateway_core::{
///     ClientProtocol, ClientStateKind, Module, SessionConfig, SessionCore,
/// };
///
/// let reflector = "127.0.0.1:30001".parse()?;
/// let mut session = SessionCore::new(SessionConfig {
///     protocol: ClientProtocol::DExtra,
///     callsign: "N0CALL".parse()?,
///     local_module: Module::B,
///     reflector_module: Module::A,
///     peer: reflector,
/// });
/// session.enqueue_connect(Instant::now())?;
/// let request = session.pop_transmit().ok_or("no request")?;
/// assert_eq!(request.payload, b"N0CALL  BA\x0B");
///
/// session.handle_input(Instant::now(), reflector, b"N0CALL  BAACK\0")?;
/// assert_eq!(session.state_kind(), ClientStateKind::Connected);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct SessionCore {
    config: SessionConfig,
    /// What the `DPlus` login server listed.
    hosts: Option<HostDirectory>,
    phase: Phase,
    outbox: VecDeque<Transmit>,
    events: VecDeque<Event>,
}

/// Progress of the link.
#[derive(Debug)]
enum Phase {
    Configured,
    Authenticated,
    /// The station asked for the link.
    Connecting(Request),
    Connected(Link),
    /// The station asked for the end of the link.
    Disconnecting(Request),
    Closed(DisconnectReason),
}

/// A request that waits for its answer.
#[derive(Debug)]
struct Request {
    /// Time at which the station gives up.
    deadline: Instant,
    /// Time at which it asks again.
    repeat: Instant,
    /// The wait that ends with `repeat`.
    wait: Duration,
}

/// A link that stands.
#[derive(Debug)]
struct Link {
    /// Time of the next poll.
    next_poll: Instant,
    /// Time at which the reflector counts as gone, unless it sends something.
    deadline: Instant,
    /// The stream of the reflector.
    received: ReceivedStream,
    /// The stream of this station.
    sent: Option<StreamEncoder>,
}

impl SessionCore {
    /// Session that has not asked for a link yet.
    #[must_use]
    pub const fn new(config: SessionConfig) -> Self {
        Self {
            config,
            hosts: None,
            phase: Phase::Configured,
            outbox: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    /// State of the session.
    #[must_use]
    pub const fn state_kind(&self) -> ClientStateKind {
        match self.phase {
            Phase::Configured => ClientStateKind::Configured,
            Phase::Authenticated => ClientStateKind::Authenticated,
            Phase::Connecting(_) => ClientStateKind::Connecting,
            Phase::Connected(_) => ClientStateKind::Connected,
            Phase::Disconnecting(_) => ClientStateKind::Disconnecting,
            Phase::Closed(_) => ClientStateKind::Closed,
        }
    }

    /// Why the session has ended. `None` until it has.
    #[must_use]
    pub const fn disconnect_reason(&self) -> Option<DisconnectReason> {
        match self.phase {
            Phase::Closed(reason) => Some(reason),
            _ => None,
        }
    }

    /// Address of the reflector.
    #[must_use]
    pub const fn peer(&self) -> SocketAddr {
        self.config.peer
    }

    /// Callsign of the station.
    #[must_use]
    pub fn callsign(&self) -> Callsign {
        self.config.callsign.into()
    }

    /// Module of the station.
    #[must_use]
    pub const fn local_module(&self) -> Module {
        self.config.local_module
    }

    /// Module of the reflector.
    #[must_use]
    pub const fn reflector_module(&self) -> Module {
        self.config.reflector_module
    }

    /// Protocol of the link.
    #[must_use]
    pub const fn protocol_kind(&self) -> ProtocolKind {
        self.config.protocol.kind()
    }

    /// Reflectors that the `DPlus` login server listed. `None` before
    /// [`Self::attach_host_list`].
    #[must_use]
    pub const fn host_list(&self) -> Option<&HostDirectory> {
        self.hosts.as_ref()
    }

    const fn station(&self) -> RepeaterIdentity {
        RepeaterIdentity {
            callsign: self.config.callsign,
            module: self.config.local_module,
        }
    }

    // ── Operations ────────────────────────────────────────────

    /// Takes the answer of the `DPlus` login server. [`Self::enqueue_connect`]
    /// needs it for `DPlus`.
    ///
    /// # Errors
    ///
    /// [`StateError::WrongState`] for another protocol, or if the session is
    /// not in [`ClientStateKind::Configured`].
    pub fn attach_host_list(&mut self, hosts: HostDirectory) -> Result<(), StateError> {
        if !matches!(self.phase, Phase::Configured) || self.protocol_kind() != ProtocolKind::DPlus {
            return Err(self.wrong_state(StateOperation::AttachHostList));
        }
        self.hosts = Some(hosts);
        self.phase = Phase::Authenticated;
        Ok(())
    }

    /// Asks the reflector for the link.
    ///
    /// Without an answer, [`Self::handle_timeout`] sends the request again after
    /// one second, then after two, four and so on. The session reports
    /// [`Event::Connected`] or [`Event::Disconnected`], the latter also when the
    /// link does not stand after [`ProtocolKind::inactivity_timeout`]. Answers
    /// that name another station or another module are ignored.
    ///
    /// # Errors
    ///
    /// - [`StateError::WrongState`] unless the session is in
    ///   [`ClientStateKind::Configured`] or, for `DPlus`,
    ///   [`ClientStateKind::Authenticated`].
    /// - [`StateError::DeadlineOverflow`] if the clock ends before the wait.
    pub fn enqueue_connect(&mut self, now: Instant) -> Result<(), StateError> {
        let deadline = self.silence_deadline(now)?;
        let ready = match self.phase {
            Phase::Configured => self.protocol_kind() != ProtocolKind::DPlus,
            Phase::Authenticated => true,
            _ => false,
        };
        if !ready {
            return Err(self.wrong_state(StateOperation::Connect));
        }
        self.send(self.link_request());
        self.phase = Phase::Connecting(Request::new(now, deadline));
        Ok(())
    }

    /// Asks the reflector to end the link, or gives up the request for it.
    ///
    /// The session then waits two seconds for the answer, polls no more and
    /// ignores voice. After the first second, [`Self::handle_timeout`] sends the
    /// request again. A late answer to the request for the link does not count.
    /// The session reports [`Event::Disconnected`] either way.
    ///
    /// # Errors
    ///
    /// - [`StateError::WrongState`] unless the session is in
    ///   [`ClientStateKind::Connecting`] or [`ClientStateKind::Connected`].
    /// - [`StateError::DeadlineOverflow`] if the clock ends before the wait.
    pub fn enqueue_disconnect(&mut self, now: Instant) -> Result<(), StateError> {
        let deadline = now
            .checked_add(UNLINK_TIMEOUT)
            .ok_or(StateError::DeadlineOverflow)?;
        if !matches!(self.phase, Phase::Connecting(_) | Phase::Connected(_)) {
            return Err(self.wrong_state(StateOperation::Disconnect));
        }
        self.send_unlink();
        self.phase = Phase::Disconnecting(Request::new(now, deadline));
        Ok(())
    }

    /// Starts a voice stream.
    ///
    /// `DPlus` and `DExtra` send the header five times, in case datagrams get
    /// lost. `DCS` sends it with every frame and has no packet for it alone, so
    /// nothing is sent before the first frame. A stream that was running is
    /// over, without an end for the reflector.
    ///
    /// # Errors
    ///
    /// [`StateError::WrongState`] unless the session is in
    /// [`ClientStateKind::Connected`].
    pub fn enqueue_send_header(
        &mut self,
        header: &DstarHeader,
        stream_id: StreamId,
    ) -> Result<(), StateError> {
        let stream = StreamEncoder {
            protocol: self.protocol_kind(),
            stream_id,
            header: *header,
        };
        self.link(StateOperation::SendHeader)?.sent = Some(stream);
        for packet in stream.encode_start() {
            self.send(packet);
        }
        Ok(())
    }

    /// Sends a frame of the voice stream.
    ///
    /// # Errors
    ///
    /// - [`StateError::WrongState`] unless the session is in
    ///   [`ClientStateKind::Connected`].
    /// - [`StateError::StreamNotStarted`] if `stream_id` is not the stream of
    ///   the last header, or has ended.
    pub fn enqueue_send_voice(
        &mut self,
        stream_id: StreamId,
        sequence: FrameSequence,
        frame: &VoiceFrame,
    ) -> Result<(), StateError> {
        let stream = self
            .link(StateOperation::SendVoice)?
            .sent
            .filter(|stream| stream.stream_id == stream_id)
            .ok_or(StateError::StreamNotStarted { stream_id })?;
        self.send(stream.encode_frame(sequence, frame));
        Ok(())
    }

    /// Ends the voice stream. `sequence` is the number that its next frame
    /// would have had.
    ///
    /// # Errors
    ///
    /// The same as [`Self::enqueue_send_voice`].
    pub fn enqueue_send_eot(
        &mut self,
        stream_id: StreamId,
        sequence: FrameSequence,
    ) -> Result<(), StateError> {
        let stream = self
            .link(StateOperation::SendEot)?
            .sent
            .take_if(|stream| stream.stream_id == stream_id)
            .ok_or(StateError::StreamNotStarted { stream_id })?;
        self.send(stream.encode_end(sequence));
        Ok(())
    }

    // ── Input ─────────────────────────────────────────────────

    /// Takes a datagram that arrived from `peer`.
    ///
    /// Datagrams of other senders and those that are no packet of the protocol
    /// are ignored with a debug line in the log: reflectors send packets that
    /// nobody has described, and a link survives them.
    ///
    /// # Errors
    ///
    /// [`StateError::DeadlineOverflow`] if the clock ends before the reflector
    /// could count as gone.
    pub fn handle_input(
        &mut self,
        now: Instant,
        peer: SocketAddr,
        datagram: &[u8],
    ) -> Result<(), StateError> {
        if matches!(self.phase, Phase::Closed(_)) {
            return Ok(());
        }
        if peer != self.config.peer {
            tracing::debug!(
                %peer,
                expected = %self.config.peer,
                length = datagram.len(),
                "ignored a datagram of another sender"
            );
            return Ok(());
        }
        let deadline = self.silence_deadline(now)?;
        let mut diagnostics = Vec::new();
        match Packet::decode(self.protocol_kind(), datagram, &mut diagnostics) {
            Ok(packet) => self.on_packet(now, deadline, packet, diagnostics),
            Err(error) => tracing::debug!(
                target: "dstar_gateway_core::codec",
                protocol = %self.protocol_kind(),
                %peer,
                %error,
                "ignored a datagram that is no packet of the protocol"
            ),
        }
        Ok(())
    }

    fn on_packet(
        &mut self,
        now: Instant,
        deadline: Instant,
        packet: Packet,
        diagnostics: Vec<Diagnostic>,
    ) {
        match &mut self.phase {
            Phase::Connecting(_) => self.on_link_answer(now, deadline, packet),
            Phase::Connected(link) => match packet {
                Packet::Poll(_) => {
                    link.deadline = deadline;
                    self.events.push_back(Event::Keepalive {
                        peer: self.config.peer,
                    });
                }
                Packet::Voice(voice) => {
                    link.deadline = deadline;
                    let module = self.config.reflector_module;
                    let is_elsewhere = matches!(self.config.protocol, ClientProtocol::DPlus)
                        && voice
                            .header()
                            .is_some_and(|header| !is_on_module(&header, module));
                    if !is_elsewhere {
                        link.on_voice(now, voice, diagnostics, &mut self.events);
                    }
                }
                Packet::Unlink { station } if self.is_this_link(station) => {
                    self.close(DisconnectReason::EndedByReflector);
                }
                _ => {}
            },
            Phase::Disconnecting(_) => {
                if self.confirms_unlink(packet) {
                    self.close(DisconnectReason::UnlinkAcked);
                }
            }
            Phase::Configured | Phase::Authenticated | Phase::Closed(_) => {}
        }
    }

    /// Takes the answer to the request for the link.
    fn on_link_answer(&mut self, now: Instant, deadline: Instant, packet: Packet) {
        let callsign = self.callsign();
        let station = self.station();
        let module = self.config.reflector_module;
        match packet {
            Packet::Link1 => self.send(dplus::encode_link2(self.config.callsign).to_vec()),
            // Some reflectors accept a DPlus request by returning it.
            Packet::Link2Reply {
                result: Link2Result::Accept,
            } => self.connect(now, deadline),
            Packet::Link2 { callsign: named } if named == callsign => self.connect(now, deadline),
            Packet::LinkAck {
                station: named,
                reflector_module,
            } if (named, reflector_module) == (station, module) => self.connect(now, deadline),
            Packet::Link2Reply { result } => {
                if let Link2Result::Unknown { reply } = result {
                    tracing::debug!(
                        target: "dstar_gateway_core::session::client",
                        reply = %reply.escape_ascii(),
                        "LINK2 answered with an unknown word: link refused"
                    );
                }
                self.close(DisconnectReason::Rejected);
            }
            Packet::LinkNak {
                station: named,
                reflector_module,
            } if named == station && reflector_module.is_none_or(|named| named == module) => {
                self.close(DisconnectReason::Rejected);
            }
            _ => {}
        }
    }

    /// Whether an unlink of the reflector that names `station` ends this link.
    ///
    /// - `DPlus` has no name in it
    ///   (`ircDDBGateway/Common/DPlusHandler.cpp:703-710`).
    /// - `ircDDBGateway` names itself with the module of the link
    ///   (`ircDDBGateway/Common/DExtraHandler.cpp:778-791` and
    ///   `ircDDBGateway/Common/DCSHandler.cpp:685-698`). Its callsign tells
    ///   nothing: the own gateway of a station can have that of the station.
    /// - `xlxd` names nobody in `DExtra` (`xlxd/src/cdextraprotocol.cpp:538-542`)
    ///   and the station in `DCS` (`xlxd/src/cdcsprotocol.cpp:524-533`).
    fn is_this_link(&self, station: Option<RepeaterIdentity>) -> bool {
        station.is_none_or(|named| {
            named == self.station() || named.module == self.config.reflector_module
        })
    }

    /// Whether the reflector confirms with `packet` that the link is over.
    ///
    /// `DPlus` returns the request, `DExtra` has a packet of its own, and `DCS`
    /// answers with a NAK that names no module. A reflector that ends the link at
    /// the same time says as much. A late answer to the request for the link
    /// does not.
    fn confirms_unlink(&self, packet: Packet) -> bool {
        match packet {
            Packet::Unlinked => true,
            Packet::Unlink { station } => self.is_this_link(station),
            Packet::LinkNak {
                station,
                reflector_module: None,
            } => station == self.station(),
            _ => false,
        }
    }

    /// Does what is due at `now`:
    ///
    /// - ends a voice stream that has been silent for two seconds
    ///   ([`VoiceEndReason::Inactivity`]);
    /// - closes the session if the reflector has been silent for too long
    ///   ([`DisconnectReason::KeepaliveInactivity`]), or has not confirmed the
    ///   end of the link ([`DisconnectReason::DisconnectTimeout`]);
    /// - repeats a request that has no answer;
    /// - polls the reflector.
    ///
    /// If the clock cannot represent the next deadline, the session closes with
    /// [`DisconnectReason::ClockRange`] and drops the datagrams that wait to be
    /// sent.
    pub fn handle_timeout(&mut self, now: Instant) {
        if self.silence_deadline(now).is_err() {
            if !matches!(self.phase, Phase::Closed(_)) {
                self.outbox.clear();
                self.close(DisconnectReason::ClockRange);
            }
            return;
        }
        match &mut self.phase {
            Phase::Connected(link) => {
                if let Some(stream_id) = link.received.expire(now) {
                    self.events.push_back(Event::VoiceEnd {
                        stream_id,
                        reason: VoiceEndReason::Inactivity,
                    });
                }
                if now >= link.deadline {
                    self.close(DisconnectReason::KeepaliveInactivity);
                } else if now >= link.next_poll {
                    link.next_poll = now + self.config.protocol.kind().poll_interval();
                    self.send(self.poll().encode());
                }
            }
            Phase::Connecting(request) => {
                if now >= request.deadline {
                    self.close(DisconnectReason::KeepaliveInactivity);
                } else if request.repeats(now) {
                    self.send(self.link_request());
                }
            }
            Phase::Disconnecting(request) => {
                if now >= request.deadline {
                    self.close(DisconnectReason::DisconnectTimeout);
                } else if request.repeats(now) {
                    self.send_unlink();
                }
            }
            Phase::Configured | Phase::Authenticated | Phase::Closed(_) => {}
        }
    }

    // ── Output ────────────────────────────────────────────────

    /// Next datagram to send.
    pub fn pop_transmit(&mut self) -> Option<Transmit> {
        self.outbox.pop_front()
    }

    /// Next event.
    pub fn pop_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Time of the next [`Self::handle_timeout`].
    ///
    /// `None` as long as nothing but a call can change the session.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Configured | Phase::Authenticated | Phase::Closed(_) => None,
            Phase::Connecting(request) | Phase::Disconnecting(request) => {
                Some(request.repeat.min(request.deadline))
            }
            Phase::Connected(link) => {
                let link_deadline = link.next_poll.min(link.deadline);
                let stream_deadline = link.received.deadline().unwrap_or(link_deadline);
                Some(link_deadline.min(stream_deadline))
            }
        }
    }

    // ── Helpers ───────────────────────────────────────────────

    /// Time at which the reflector counts as gone if it sends nothing after
    /// `now`. No other wait of the session is longer.
    fn silence_deadline(&self, now: Instant) -> Result<Instant, StateError> {
        now.checked_add(self.protocol_kind().inactivity_timeout())
            .ok_or(StateError::DeadlineOverflow)
    }

    fn send(&mut self, payload: Vec<u8>) {
        self.outbox.push_back(Transmit {
            dst: self.config.peer,
            payload,
        });
    }

    /// The packet that asks for the link. In `DPlus` a second one follows its
    /// answer.
    fn link_request(&self) -> Vec<u8> {
        let module = self.config.reflector_module;
        match self.config.protocol {
            ClientProtocol::DPlus => dplus::LINK1.to_vec(),
            ClientProtocol::DExtra => dextra::encode_link(self.station(), module).to_vec(),
            ClientProtocol::Dcs(reflector) => {
                dcs::encode_link(self.station(), module, reflector, dcs::GatewayType::Dongle)
                    .to_vec()
            }
        }
    }

    /// Sends the request to end the link: twice for `DPlus`
    /// (`ircDDBGateway/Common/DPlusHandler.cpp:415-416`) and `DExtra`
    /// (`ircDDBGateway/Common/DExtraProtocolHandler.cpp:106`), once for `DCS`
    /// (`ircDDBGateway/Common/DCSHandler.cpp:367-368`).
    fn send_unlink(&mut self) {
        let (request, copies) = match self.config.protocol {
            ClientProtocol::DPlus => (dplus::UNLINK.to_vec(), 2),
            ClientProtocol::DExtra => (dextra::encode_unlink(self.station()).to_vec(), 2),
            ClientProtocol::Dcs(reflector) => {
                (dcs::encode_unlink(self.station(), reflector).to_vec(), 1)
            }
        };
        for packet in vec![request; copies] {
            self.send(packet);
        }
    }

    fn poll(&self) -> Poll {
        let callsign = self.callsign();
        match self.config.protocol {
            ClientProtocol::DPlus => Poll::DPlus,
            ClientProtocol::DExtra => Poll::DExtra { callsign },
            ClientProtocol::Dcs(reflector) => Poll::Dcs {
                callsign,
                reflector: reflector.into(),
            },
        }
    }

    /// The reflector accepted the link.
    fn connect(&mut self, now: Instant, deadline: Instant) {
        self.phase = Phase::Connected(Link {
            next_poll: now + self.protocol_kind().poll_interval(),
            deadline,
            received: ReceivedStream::default(),
            sent: None,
        });
        self.events.push_back(Event::Connected {
            peer: self.config.peer,
        });
    }

    /// The link is over, or did not come about.
    fn close(&mut self, reason: DisconnectReason) {
        self.phase = Phase::Closed(reason);
        self.events.push_back(Event::Disconnected { reason });
    }

    /// The link, which `operation` needs.
    const fn link(&mut self, operation: StateOperation) -> Result<&mut Link, StateError> {
        let refused = self.wrong_state(operation);
        match &mut self.phase {
            Phase::Connected(link) => Ok(link),
            _ => Err(refused),
        }
    }

    const fn wrong_state(&self, operation: StateOperation) -> StateError {
        StateError::WrongState {
            operation,
            state: self.state_kind(),
            protocol: self.protocol_kind(),
        }
    }
}

/// Whether a call with this header is on `module` of a `DPlus` reflector.
///
/// Such a reflector sends the calls of all its modules to every station
/// (`xlxd/src/cdplusprotocol.cpp:294`). A station takes those that name its
/// module in RPT1 or RPT2 (`ircDDBGateway/Common/DPlusHandler.cpp:591`). The
/// rest of the name does not count, because `REF` can come as `XRF`
/// (`xlxd/src/cdplusprotocol.cpp:347-377`).
fn is_on_module(header: &DstarHeader, module: Module) -> bool {
    [header.rpt1, header.rpt2].iter().any(|repeater| {
        let [name @ .., letter] = repeater.as_bytes();
        let name = str::from_utf8(name).ok();
        name.and_then(ProtocolKind::from_reflector_prefix).is_some() && *letter == module.as_byte()
    })
}

impl Request {
    /// A request that is sent at `now`.
    fn new(now: Instant, deadline: Instant) -> Self {
        Self {
            deadline,
            repeat: now + FIRST_WAIT,
            wait: FIRST_WAIT,
        }
    }

    /// Whether the request has to be sent again at `now`. If so, the next wait
    /// begins.
    fn repeats(&mut self, now: Instant) -> bool {
        let due = now >= self.repeat;
        if due {
            self.wait *= 2;
            self.repeat = now + self.wait;
        }
        due
    }
}

impl Link {
    /// Reports what a voice packet of the reflector means for its stream.
    ///
    /// `diagnostics` are the findings of the decoder about this packet. They
    /// belong to the event that starts a stream, and are dropped otherwise.
    fn on_voice(
        &mut self,
        now: Instant,
        voice: VoicePacket,
        diagnostics: Vec<Diagnostic>,
        events: &mut VecDeque<Event>,
    ) {
        let stream_id = voice.stream_id();
        if let Some(header) = voice.header() {
            let opening = self.received.open(now, stream_id);
            tracing::trace!(
                target: "dstar_gateway_core::session::client",
                %stream_id,
                ?opening,
                "voice header"
            );
            if let Opening::New { silent } = opening {
                if let Some(stream_id) = silent {
                    events.push_back(Event::VoiceEnd {
                        stream_id,
                        reason: VoiceEndReason::Inactivity,
                    });
                }
                events.push_back(Event::VoiceStart {
                    stream_id,
                    header,
                    diagnostics,
                });
            }
        }
        match voice {
            VoicePacket::Frame { seq, frame, .. } if self.received.frame(now, stream_id) => {
                events.push_back(Event::VoiceFrame {
                    stream_id,
                    seq,
                    frame,
                });
            }
            VoicePacket::End { .. } if self.received.end(stream_id) => {
                events.push_back(Event::VoiceEnd {
                    stream_id,
                    reason: VoiceEndReason::Eot,
                });
            }
            _ => {}
        }
    }
}
