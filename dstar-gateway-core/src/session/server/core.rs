//! The session of a reflector with one station, for all protocols.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Instant;

use crate::codec::{
    Link2Result, Packet, Poll, VoicePacket, dplus, encode_link_ack, encode_link_nak,
};
use crate::session::driver::Transmit;
use crate::session::stream::{Opening, ReceivedStream};
use crate::types::{Callsign, Module, ProtocolKind, RepeaterIdentity};

use super::event::ServerEvent;
use super::state::ServerStateKind;

/// Session of a reflector with one station.
///
/// The endpoint makes a session for each station, and passes it the packets of
/// that station. It decides who may link; the session accepts everyone. A
/// station keeps its callsign and module until its link ends, and a session
/// whose link has ended ignores everything.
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
    reflector_module: Module,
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
    Linked {
        callsign: Callsign,
        /// Module of the station. `DPlus` does not name one; the module of the
        /// reflector stands for it.
        module: Module,
        /// The voice stream of the station.
        stream: ReceivedStream,
    },
    Closed,
}

impl ServerSessionCore {
    /// Session for a station that has not linked yet.
    ///
    /// The station can link to `reflector_module` only. `DExtra` and `DCS`
    /// requests for another module are ignored; `DPlus` requests name none.
    #[must_use]
    pub const fn new(protocol: ProtocolKind, peer: SocketAddr, reflector_module: Module) -> Self {
        Self {
            protocol,
            peer,
            reflector_module,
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
            LinkState::Linked { stream, .. } if stream.is_running() => ServerStateKind::Streaming,
            LinkState::Linked { .. } => ServerStateKind::Linked,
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

    /// Module of the reflector.
    #[must_use]
    pub const fn reflector_module(&self) -> Module {
        self.reflector_module
    }

    /// Callsign of the linked station.
    #[must_use]
    pub const fn client_callsign(&self) -> Option<Callsign> {
        match &self.state {
            LinkState::Linked { callsign, .. } => Some(*callsign),
            _ => None,
        }
    }

    /// Module of the linked station. For `DPlus`, whose requests name none, this
    /// is the module of the reflector.
    #[must_use]
    pub const fn client_module(&self) -> Option<Module> {
        match &self.state {
            LinkState::Linked { module, .. } => Some(*module),
            _ => None,
        }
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
            } => self.on_link(station, reflector_module),
            Packet::Unlink { station } => self.on_unlink(station),
            Packet::Poll(poll) => self.on_poll(poll),
            Packet::Voice(voice) => self.on_voice(now, voice),
            Packet::Link2Reply { .. } | Packet::LinkAck { .. } | Packet::LinkNak { .. } => {}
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
        let result = match &self.state {
            LinkState::Link1Received => {
                self.link(callsign, self.reflector_module);
                Link2Result::Accept
            }
            LinkState::Linked { callsign: ours, .. } if *ours == callsign => Link2Result::Accept,
            LinkState::Linked { .. } => Link2Result::Busy,
            // Without LINK1 there is no answer. The station repeats LINK1 by
            // its own timer.
            LinkState::Unknown | LinkState::Closed => return,
        };
        self.send(dplus::encode_link2_reply(result).to_vec());
        if result == Link2Result::Accept {
            self.report_link(callsign);
        }
    }

    /// The linked station may repeat its request, because the answer can get
    /// lost. A stream of it goes on.
    fn on_link(&mut self, station: RepeaterIdentity, reflector_module: Module) {
        if reflector_module != self.reflector_module {
            return;
        }
        let callsign = station.callsign.into();
        if !matches!(self.state, LinkState::Linked { .. }) {
            self.link(callsign, station.module);
        } else if !self.is_linked(station) {
            return;
        }
        self.send(encode_link_ack(station, reflector_module).to_vec());
        self.report_link(callsign);
    }

    /// `DPlus` reflectors return the request, and `DCS` reflectors answer it with
    /// a NAK that names no module. `DExtra` has no answer for the stations that
    /// this crate serves.
    fn on_unlink(&mut self, station: Option<RepeaterIdentity>) {
        match station {
            None if matches!(self.state, LinkState::Unknown) => return,
            None => self.send(dplus::UNLINK.to_vec()),
            Some(station) if !self.is_linked(station) => return,
            Some(station) if self.protocol == ProtocolKind::Dcs => {
                self.send(encode_link_nak(station, None).to_vec());
            }
            Some(_) => {}
        }
        self.state = LinkState::Closed;
        self.events
            .push_back(ServerEvent::ClientUnlinked { peer: self.peer });
    }

    fn on_poll(&mut self, poll: Poll) {
        if let LinkState::Linked { callsign, .. } = &self.state
            && poll.callsign().is_none_or(|named| named == *callsign)
        {
            self.send(poll.encode());
        }
    }

    fn on_voice(&mut self, now: Instant, voice: VoicePacket) {
        let LinkState::Linked { stream, .. } = &mut self.state else {
            return;
        };
        let peer = self.peer;
        let stream_id = voice.stream_id();
        if let Some(header) = voice.header()
            && let Opening::New { .. } = stream.open(now, stream_id)
        {
            self.events.push_back(ServerEvent::ClientStreamStarted {
                peer,
                stream_id,
                header,
            });
        }
        match voice {
            VoicePacket::Frame { seq, frame, .. } if stream.frame(now, stream_id) => {
                self.events.push_back(ServerEvent::ClientStreamFrame {
                    peer,
                    stream_id,
                    seq,
                    frame,
                });
            }
            VoicePacket::End { seq, .. } if stream.end(stream_id) => {
                self.events.push_back(ServerEvent::ClientStreamEnded {
                    peer,
                    stream_id,
                    seq,
                });
            }
            _ => {}
        }
    }

    fn link(&mut self, callsign: Callsign, module: Module) {
        self.state = LinkState::Linked {
            callsign,
            module,
            stream: ReceivedStream::default(),
        };
    }

    fn is_linked(&self, station: RepeaterIdentity) -> bool {
        (self.client_callsign(), self.client_module())
            == (Some(station.callsign.into()), Some(station.module))
    }

    fn report_link(&mut self, callsign: Callsign) {
        self.events.push_back(ServerEvent::ClientLinked {
            peer: self.peer,
            callsign,
            module: self.reflector_module,
        });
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
