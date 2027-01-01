//! The session of a reflector with one station, for all protocols.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Instant;

use crate::codec::{
    Link2Result, Packet, Poll, VoicePacket, dextra, dplus, encode_link_ack, encode_link_nak,
};
use crate::session::client::VoiceEndReason;
use crate::session::driver::Transmit;
use crate::session::stream::{Opening, ReceivedStream};
use crate::types::{Callsign, Module, ProtocolKind, RepeaterIdentity, StreamId};

use super::event::{ServerEvent, UnlinkReason};
use super::state::ServerStateKind;

/// Session of a reflector with one station.
///
/// The endpoint makes a session for each station, and passes it the packets of
/// that station. It decides who may link; the session accepts everyone. A
/// station has one link at a time: a request for another module, or with
/// another callsign, replaces the one that it has. A session whose link the
/// station has ended ignores everything.
///
/// A station sends one voice stream at a time. Frames and ends of any other
/// stream are ignored, and so is its header, unless the running stream has been
/// silent for 500 ms: its end was lost then, and the other stream replaces it.
///
/// ```
/// use std::time::Instant;
///
/// use dstar_gateway_core::codec::Packet;
/// use dstar_gateway_core::{Module, NullSink, ProtocolKind, ServerEvent, ServerSessionCore};
///
/// let station = "127.0.0.1:40001".parse()?;
/// let mut session = ServerSessionCore::new(ProtocolKind::DExtra, station, Module::A);
/// let request = Packet::decode(ProtocolKind::DExtra, b"N0CALL  BA\0", &mut NullSink)?;
/// session.handle_packet(Instant::now(), request);
///
/// assert!(matches!(session.pop_event(), Some(ServerEvent::ClientLinked { .. })));
/// let answer = session.pop_transmit().ok_or("no answer")?;
/// assert_eq!(answer.payload, b"N0CALL  BAACK\0");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ServerSessionCore {
    protocol: ProtocolKind,
    peer: SocketAddr,
    default_module: Module,
    state: LinkState,
    outbox: VecDeque<Transmit>,
    events: VecDeque<ServerEvent>,
}

/// Progress of the link.
#[derive(Debug)]
enum LinkState {
    Unknown,
    /// `DPlus` only: LINK1 is answered, and LINK2 has not come yet.
    Link1Received,
    Linked(Link),
    Closed,
}

/// The link of a station, and the voice that comes over it.
#[derive(Debug)]
struct Link {
    callsign: Callsign,
    /// Module of the station. `DPlus` does not name one; the module of the
    /// reflector stands for it.
    module: Module,
    reflector_module: Module,
    /// Whether the station asked for [`Packet::Unlinked`].
    wants_unlinked: bool,
    /// The voice stream of the station.
    stream: ReceivedStream,
}

impl Link {
    fn is_of(&self, station: RepeaterIdentity) -> bool {
        self.callsign == station.callsign.into() && self.module == station.module
    }

    /// Whether both join the same modules of the same station and reflector.
    fn is_same(&self, other: &Self) -> bool {
        (self.callsign, self.module, self.reflector_module)
            == (other.callsign, other.module, other.reflector_module)
    }
}

impl ServerSessionCore {
    /// Session for a station that has not linked yet.
    ///
    /// `default_module` is the module of a `DPlus` station, whose requests name
    /// none. All others choose theirs.
    #[must_use]
    pub const fn new(protocol: ProtocolKind, peer: SocketAddr, default_module: Module) -> Self {
        Self {
            protocol,
            peer,
            default_module,
            state: LinkState::Unknown,
            outbox: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    /// State of the session.
    #[must_use]
    pub const fn state_kind(&self) -> ServerStateKind {
        match &self.state {
            LinkState::Unknown | LinkState::Link1Received => ServerStateKind::Unknown,
            LinkState::Linked(link) if link.stream.id().is_some() => ServerStateKind::Streaming,
            LinkState::Linked(_) => ServerStateKind::Linked,
            LinkState::Closed => ServerStateKind::Closed,
        }
    }

    /// Address of the station.
    #[must_use]
    pub const fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// Protocol of the session.
    #[must_use]
    pub const fn protocol_kind(&self) -> ProtocolKind {
        self.protocol
    }

    const fn link(&self) -> Option<&Link> {
        match &self.state {
            LinkState::Linked(link) => Some(link),
            _ => None,
        }
    }

    /// Module of the reflector that the station is linked to.
    #[must_use]
    pub fn reflector_module(&self) -> Option<Module> {
        self.link().map(|link| link.reflector_module)
    }

    /// Callsign of the linked station.
    #[must_use]
    pub fn client_callsign(&self) -> Option<Callsign> {
        self.link().map(|link| link.callsign)
    }

    /// Module of the linked station. For `DPlus`, whose requests name none, this
    /// is the module of the reflector.
    #[must_use]
    pub fn client_module(&self) -> Option<Module> {
        self.link().map(|link| link.module)
    }

    /// Voice stream that the station sends, until its end arrives or another one
    /// replaces it.
    #[must_use]
    pub fn stream_id(&self) -> Option<StreamId> {
        self.link()?.stream.id()
    }

    /// Takes a packet of the station, which was read with the protocol of the
    /// session.
    ///
    /// Packets that do not fit the state of the link, and those that only a
    /// reflector sends, are ignored.
    pub fn handle_packet(&mut self, now: Instant, packet: Packet) {
        if matches!(self.state, LinkState::Closed) {
            return;
        }
        match packet {
            Packet::Link1 => self.on_link1(),
            Packet::Link2 { callsign } => self.on_link2(callsign),
            Packet::Link {
                station,
                reflector_module,
                wants_unlinked,
            } => self.on_link(station, reflector_module, wants_unlinked),
            Packet::Unlink { station } => self.on_unlink(station),
            Packet::Poll(poll) => self.on_poll(poll),
            Packet::Voice(voice) => self.on_voice(now, voice),
            Packet::Link2Reply { .. }
            | Packet::LinkAck { .. }
            | Packet::LinkNak { .. }
            | Packet::Unlinked => {}
        }
    }

    /// A station repeats LINK1 until it is answered, and sends it anew after a
    /// restart.
    fn on_link1(&mut self) {
        if matches!(self.state, LinkState::Unknown) {
            self.state = LinkState::Link1Received;
        }
        self.send(dplus::LINK1.to_vec());
    }

    fn on_link2(&mut self, callsign: Callsign) {
        // Without LINK1 there is no answer. The station repeats LINK1 by its own
        // timer.
        if matches!(self.state, LinkState::Unknown) {
            return;
        }
        self.start_or_keep(Link {
            callsign,
            module: self.default_module,
            reflector_module: self.default_module,
            wants_unlinked: false,
            stream: ReceivedStream::default(),
        });
        self.send(dplus::encode_link2_reply(Link2Result::Accept).to_vec());
        self.report_link();
    }

    fn on_link(
        &mut self,
        station: RepeaterIdentity,
        reflector_module: Module,
        wants_unlinked: bool,
    ) {
        self.start_or_keep(Link {
            callsign: station.callsign.into(),
            module: station.module,
            reflector_module,
            wants_unlinked,
            stream: ReceivedStream::default(),
        });
        self.send(encode_link_ack(station, reflector_module).to_vec());
        self.report_link();
    }

    /// Takes the link that a station asked for.
    ///
    /// It may repeat its request, because the answer can get lost: its link and
    /// its stream go on then. Any other request comes from a station whose
    /// unlink got lost, or that has begun anew.
    fn start_or_keep(&mut self, wanted: Link) {
        if let LinkState::Linked(link) = &mut self.state
            && link.is_same(&wanted)
        {
            link.wants_unlinked = wanted.wants_unlinked;
            return;
        }
        let replaced = self.ended(UnlinkReason::Replaced);
        self.events.extend(replaced);
        self.state = LinkState::Linked(wanted);
    }

    /// `DPlus` reflectors return the request, and `DCS` reflectors answer it with
    /// a NAK that names no module.
    ///
    /// The answer of a `DExtra` reflector depends on the station: one that asked
    /// for [`Packet::Unlinked`] gets it, another `XRF` reflector gets its request
    /// back, and all others get nothing (`xlxd/src/cdextraprotocol.cpp:169-187`
    /// and `:399-410`).
    ///
    /// In `DExtra` and `DCS`, a request that does not name the linked station is
    /// ignored.
    fn on_unlink(&mut self, station: Option<RepeaterIdentity>) {
        let ended = self.ended(UnlinkReason::Requested);
        match station {
            None if self.protocol != ProtocolKind::DPlus => return,
            None if matches!(self.state, LinkState::Unknown) => return,
            None => self.send(dplus::UNLINK.to_vec()),
            Some(station) if !self.is_linked(station) => return,
            Some(station) if self.protocol == ProtocolKind::Dcs => {
                self.send(encode_link_nak(station, None).to_vec());
            }
            Some(_) if self.wants_unlinked() => self.send(dextra::UNLINKED.to_vec()),
            Some(station) if station.callsign.as_bytes().starts_with(b"XRF") => {
                self.send(dextra::encode_unlink(station).to_vec());
            }
            Some(_) => {}
        }
        self.state = LinkState::Closed;
        self.events.extend(ended);
    }

    fn on_poll(&mut self, poll: Poll) {
        if let Some(link) = self.link()
            && poll.callsign().is_none_or(|named| named == link.callsign)
        {
            self.send(poll.encode());
        }
    }

    fn on_voice(&mut self, now: Instant, voice: VoicePacket) {
        let LinkState::Linked(link) = &mut self.state else {
            return;
        };
        let (peer, module) = (self.peer, link.reflector_module);
        let stream_id = voice.stream_id();
        if let Some(header) = voice.header()
            && let Opening::New { .. } = link.stream.open(now, stream_id)
        {
            self.events.push_back(ServerEvent::ClientStreamStarted {
                peer,
                module,
                stream_id,
                header,
            });
        }
        match voice {
            VoicePacket::Frame { seq, frame, .. } if link.stream.frame(now, stream_id) => {
                self.events.push_back(ServerEvent::ClientStreamFrame {
                    peer,
                    module,
                    stream_id,
                    seq,
                    frame,
                });
            }
            VoicePacket::End { .. } if link.stream.end(stream_id) => {
                self.events.push_back(ServerEvent::ClientStreamEnded {
                    peer,
                    module,
                    stream_id,
                    reason: VoiceEndReason::Eot,
                });
            }
            _ => {}
        }
    }

    /// The report that the link ends. A `DPlus` station has none between its two
    /// link requests.
    fn ended(&self, reason: UnlinkReason) -> Option<ServerEvent> {
        self.link().map(|link| ServerEvent::ClientUnlinked {
            peer: self.peer,
            callsign: link.callsign,
            module: link.reflector_module,
            reason,
        })
    }

    fn wants_unlinked(&self) -> bool {
        self.link().is_some_and(|link| link.wants_unlinked)
    }

    fn is_linked(&self, station: RepeaterIdentity) -> bool {
        self.link().is_some_and(|link| link.is_of(station))
    }

    fn report_link(&mut self) {
        let linked = self.link().map(|link| ServerEvent::ClientLinked {
            peer: self.peer,
            callsign: link.callsign,
            module: link.reflector_module,
        });
        self.events.extend(linked);
    }

    fn send(&mut self, payload: Vec<u8>) {
        self.outbox.push_back(Transmit {
            dst: self.peer,
            payload,
        });
    }

    /// Next datagram to send.
    pub fn pop_transmit(&mut self) -> Option<Transmit> {
        self.outbox.pop_front()
    }

    /// Next event.
    pub fn pop_event(&mut self) -> Option<ServerEvent> {
        self.events.pop_front()
    }
}
