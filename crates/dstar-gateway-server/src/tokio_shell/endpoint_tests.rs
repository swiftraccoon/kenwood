//! Tests of an endpoint. Most of them hold for every protocol.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::PoisonError;
use std::sync::atomic::{AtomicUsize, Ordering};

use dstar_gateway_core::codec::VoicePacket;
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::session::server::ServerStateKind;
use dstar_gateway_core::types::{Callsign, RoutingCallsign};
use station::{STREAM, Station};

use super::*;
use crate::FrameRate;
use crate::reflector::{
    AllowAllAuthorizer, DenyAllAuthorizer, ReadOnlyAuthorizer, ReflectorConfigBuilder,
};

#[path = "../../tests/common/station.rs"]
mod station;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
const OTHER_STREAM: StreamId = const { StreamId::new(0x5678).unwrap() };
const REFLECTOR: RoutingCallsign = match RoutingCallsign::from_padded_bytes(*b"REF030 ") {
    Ok(callsign) => callsign,
    Err(_) => unreachable!(),
};
const SECOND: Duration = Duration::from_secs(1);

/// Configuration with the modules C and D.
fn config() -> ReflectorConfigBuilder<RoutingCallsign, BTreeSet<Module>, SocketAddr> {
    ReflectorConfig::builder()
        .callsign(REFLECTOR)
        .modules([Module::C, Module::D])
        .bind(LOOPBACK)
}

fn open_endpoint(protocol: ProtocolKind) -> Result<ProtocolEndpoint, crate::ConfigError> {
    let config = config().build()?;
    Ok(ProtocolEndpoint::new(
        protocol,
        config,
        Arc::new(AllowAllAuthorizer),
    ))
}

/// Authorizer with a decision that can change. It counts the requests.
#[derive(Debug)]
struct ScriptedAuthorizer {
    decision: std::sync::Mutex<Result<AccessPolicy, RejectReason>>,
    requests: AtomicUsize,
}

impl ScriptedAuthorizer {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            decision: std::sync::Mutex::new(Ok(AccessPolicy::ReadWrite)),
            requests: AtomicUsize::new(0),
        })
    }

    fn decide(&self, decision: Result<AccessPolicy, RejectReason>) {
        *self.decision.lock().unwrap_or_else(PoisonError::into_inner) = decision;
    }
}

impl ClientAuthorizer for ScriptedAuthorizer {
    fn authorize(&self, _request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
        let _previous = self.requests.fetch_add(1, Ordering::SeqCst);
        self.decision
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A station at its address, and the endpoint that it talks to.
#[derive(Debug, Clone, Copy)]
struct Client<'a> {
    endpoint: &'a ProtocolEndpoint,
    station: Station,
    peer: SocketAddr,
}

impl<'a> Client<'a> {
    const fn new(endpoint: &'a ProtocolEndpoint, callsign: [u8; 7], port: u16) -> Self {
        Self {
            endpoint,
            station: Station::new(endpoint.protocol(), callsign),
            peer: SocketAddr::new(LOOPBACK.ip(), port),
        }
    }

    const fn w1aw(endpoint: &'a ProtocolEndpoint) -> Self {
        Self::new(endpoint, *b"W1AW   ", 40001)
    }

    const fn n0call(endpoint: &'a ProtocolEndpoint) -> Self {
        Self::new(endpoint, *b"N0CALL ", 40002)
    }

    async fn send(self, packet: &[u8], now: Instant) -> Result<EndpointOutcome, DecodeError> {
        self.endpoint.handle_inbound(packet, self.peer, now).await
    }

    /// Asks for a link to `module` and returns the outcome of the last packet.
    async fn link(self, module: Module, now: Instant) -> Result<EndpointOutcome, DecodeError> {
        let mut outcome = EndpointOutcome::default();
        for packet in self.station.link(module) {
            outcome = self.send(&packet, now).await?;
        }
        Ok(outcome)
    }

    /// Datagram for the station.
    fn gets(self, payload: &[u8]) -> Transmit {
        Transmit {
            dst: self.peer,
            payload: payload.to_vec(),
        }
    }

    /// Answer to a request to link module C.
    fn answer(self, accepted: bool) -> Transmit {
        let packet = match (self.station.protocol, accepted) {
            (ProtocolKind::DPlus, true) => b"\x08\xC0\x04\0OKRW".to_vec(),
            (ProtocolKind::DPlus, false) => b"\x08\xC0\x04\0BUSY".to_vec(),
            (_, accepted) => {
                let word = if accepted { b"ACK\0" } else { b"NAK\0" };
                let callsign = Callsign::from(self.station.callsign);
                [callsign.as_bytes().as_slice(), b"BC", word].concat()
            }
        };
        self.gets(&packet)
    }

    // Reports about the station on module C.

    fn linked(self) -> ServerEvent {
        ServerEvent::ClientLinked {
            peer: self.peer,
            callsign: self.station.callsign.into(),
            module: Module::C,
        }
    }

    fn unlinked(self, reason: UnlinkReason) -> ServerEvent {
        ServerEvent::ClientUnlinked {
            peer: self.peer,
            callsign: self.station.callsign.into(),
            module: Module::C,
            reason,
        }
    }

    /// The refusal of a request, for `DPlus` the second one.
    fn rejected(self, reason: RejectReason) -> ServerEvent {
        ServerEvent::ClientRejected {
            peer: self.peer,
            callsign: Some(self.station.callsign.into()),
            module: (self.station.protocol != ProtocolKind::DPlus).then_some(Module::C),
            reason,
        }
    }

    fn started(self, stream_id: StreamId) -> ServerEvent {
        ServerEvent::ClientStreamStarted {
            peer: self.peer,
            module: Module::C,
            stream_id,
            header: self.station.header(),
        }
    }

    const fn frame(self, stream_id: StreamId, seq: u8) -> ServerEvent {
        ServerEvent::ClientStreamFrame {
            peer: self.peer,
            module: Module::C,
            stream_id,
            seq,
            frame: Station::voice(seq),
        }
    }

    const fn ended(self, stream_id: StreamId, reason: VoiceEndReason) -> ServerEvent {
        ServerEvent::ClientStreamEnded {
            peer: self.peer,
            module: Module::C,
            stream_id,
            reason,
        }
    }

    fn unheard(self, stream_id: StreamId) -> ServerEvent {
        ServerEvent::ClientStreamUnheard {
            peer: self.peer,
            module: Module::C,
            stream_id,
            header: self.station.header(),
        }
    }

    /// Reports of the first packet of a stream that has the module. For `DCS`
    /// it has a frame.
    fn opening(self, stream_id: StreamId) -> Vec<ServerEvent> {
        let mut events = vec![self.started(stream_id)];
        if self.station.protocol == ProtocolKind::Dcs {
            events.push(self.frame(stream_id, 0));
        }
        events
    }

    /// Number of frames in the first packet of a stream.
    const fn frames_at_start(self) -> u8 {
        match self.station.protocol {
            ProtocolKind::DPlus | ProtocolKind::DExtra => 0,
            ProtocolKind::Dcs => 1,
        }
    }

    /// The end of [`STREAM`] that the members of module C get after `frames`
    /// frames if the station sends none.
    fn end_for_members(self, frames: u8) -> VoiceRoute {
        VoiceRoute {
            module: Module::C,
            talker: self.peer,
            stream_id: STREAM,
            packets: vec![self.station.end(STREAM, frames)],
        }
    }

    async fn snapshot(self) -> Option<ClientSnapshot> {
        let clients = self.endpoint.clients_snapshot().await;
        clients.into_iter().find(|client| client.peer == self.peer)
    }
}

/// Module and stream of the voice that is forwarded, of the last one if there
/// are more.
fn forwarded(outcome: &EndpointOutcome) -> Option<(Module, StreamId)> {
    let route = outcome.voice.last()?;
    Some((route.module, route.stream_id))
}

/// Checks that the `expected` datagrams arrive at `socket`, and no others.
async fn assert_receives(socket: &UdpSocket, expected: &[Vec<u8>]) -> TestResult {
    let mut buffer = [0; 128];
    for (index, packet) in expected.iter().enumerate() {
        let receive = tokio::time::timeout(SECOND, socket.recv(&mut buffer));
        let length = receive
            .await
            .map_err(|_| format!("datagram {index} is missing"))??;
        assert_eq!(
            buffer.get(..length),
            Some(packet.as_slice()),
            "datagram {index}"
        );
    }
    let receive = tokio::time::timeout(Duration::from_millis(20), socket.recv(&mut buffer));
    assert!(receive.await.is_err(), "one datagram too many");
    Ok(())
}

#[tokio::test]
async fn a_link_request_makes_a_client_and_is_answered() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        assert_eq!(endpoint.protocol(), protocol, "protocol");
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");

        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        let outcome = client.link(Module::C, now).await?;
        let expected = EndpointOutcome {
            events: vec![client.linked()],
            datagrams: vec![client.answer(true)],
            voice: Vec::new(),
        };
        assert_eq!(outcome, expected, "{protocol}");

        let snapshot = ClientSnapshot {
            peer: client.peer,
            last_heard: now,
            module: Some(Module::C),
            client_callsign: Some(client.station.callsign.into()),
            client_module: Some(match protocol {
                ProtocolKind::DPlus => Module::C,
                ProtocolKind::DExtra | ProtocolKind::Dcs => Module::B,
            }),
            access: AccessPolicy::ReadWrite,
            send_failure_count: 0,
        };
        assert_eq!(endpoint.clients_snapshot().await, [snapshot], "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn the_first_link_packet_of_dplus_gives_no_rights() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DPlus)?;
    let client = Client::w1aw(&endpoint);
    let now = Instant::now();
    let first = [0x05, 0x00, 0x18, 0x00, 0x01];
    let outcome = client.send(&first, now).await?;
    let expected = EndpointOutcome {
        datagrams: vec![client.gets(&first)],
        ..EndpointOutcome::default()
    };
    assert_eq!(outcome, expected, "the packet is returned");

    let snapshot = client.snapshot().await.ok_or("no session")?;
    assert_eq!(snapshot.module, None, "no module");
    assert_eq!(snapshot.client_callsign, None, "nobody is named");
    assert_eq!(snapshot.access, AccessPolicy::ReadOnly, "access");
    let voice = client.send(&client.station.start(STREAM), now).await?;
    let dropped = ServerEvent::VoiceFromReadOnlyDropped {
        peer: client.peer,
        stream_id: STREAM,
    };
    assert_eq!(voice.events, [dropped], "voice needs a link");
    let nothing = EndpointOutcome::default();
    let tick = endpoint.handle_tick(now).await;
    assert_eq!(tick, nothing, "no keepalive without a link");

    let tick = endpoint.handle_tick(now + 60 * SECOND).await;
    assert_eq!(endpoint.client_count().await, 0, "it is gone");
    assert_eq!(tick, nothing, "a station without a link cannot unlink");
    Ok(())
}

#[tokio::test]
async fn an_unlinked_client_is_gone_and_can_link_again() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);

        let outcome = client.send(&client.station.unlink(), now).await?;
        let unlinked = client.unlinked(UnlinkReason::Requested);
        assert_eq!(outcome.events, [unlinked], "{protocol}");
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");
        let members = endpoint.clients.members_of_module(Module::C).await;
        assert!(members.is_empty(), "{protocol}: {members:?}");

        let outcome = client.link(Module::C, now).await?;
        assert_eq!(outcome.datagrams, [client.answer(true)], "{protocol}");
        assert_eq!(outcome.events, [client.linked()], "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_stranger_can_only_ask_for_a_link() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let stranger = Client::w1aw(&endpoint);
        let station = stranger.station;
        let mut datagrams = vec![
            station.start(STREAM),
            station.frame(STREAM, 1),
            station.end(STREAM, 2),
            station.poll(),
            station.unlink(),
        ];
        datagrams.extend((0..120).map(|length| vec![0xA5; length]));
        let mut request = station.link(Module::C);
        if protocol == ProtocolKind::DPlus {
            // The second link packet alone.
            datagrams.extend(request.pop());
        } else {
            // A request that names no valid callsign.
            for byte in request.iter_mut().filter_map(|packet| packet.first_mut()) {
                *byte = 0xFF;
            }
            datagrams.append(&mut request);
        }
        for datagram in datagrams {
            let outcome = stranger.send(&datagram, Instant::now()).await?;
            let nothing = EndpointOutcome::default();
            assert_eq!(outcome, nothing, "{protocol}: {datagram:?}");
        }
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_broken_datagram_of_a_client_is_an_error_without_effect() -> TestResult {
    for (protocol, stream_id) in [
        (ProtocolKind::DPlus, 14..16),
        (ProtocolKind::DExtra, 12..14),
        (ProtocolKind::Dcs, 43..45),
    ] {
        let endpoint = open_endpoint(protocol)?;
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);
        let before = client.snapshot().await;

        let mut packet = client.station.start(STREAM);
        packet
            .get_mut(stream_id)
            .ok_or("no stream identifier")?
            .fill(0);
        let result = client.send(&packet, now + SECOND).await;
        assert!(result.is_err(), "{protocol}: {result:?}");
        assert_eq!(client.snapshot().await, before, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_datagram_of_unknown_length_only_shows_that_the_client_is_there() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);
        let before = client.snapshot().await.ok_or("no client")?;

        let outcome = client.send(&[0; 10], now + SECOND).await?;
        assert_eq!(outcome, EndpointOutcome::default(), "{protocol}");
        let after = ClientSnapshot {
            last_heard: now + SECOND,
            ..before
        };
        assert_eq!(client.snapshot().await, Some(after), "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn one_header_of_a_station_is_enough_for_all_copies_of_the_members() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let copies = Client::w1aw(&open_endpoint(protocol)?)
            .station
            .header_copies();
        // All copies arrive, or only the last one.
        for lost in [0, copies.saturating_sub(1)] {
            let endpoint = open_endpoint(protocol)?;
            let client = Client::w1aw(&endpoint);
            let now = Instant::now();
            drop(client.link(Module::C, now).await?);

            let mut packets = Vec::new();
            for packet in client.station.transmission(45).into_iter().skip(lost) {
                let outcome = client.send(&packet, now).await?;
                assert_eq!(outcome.datagrams, [], "{protocol}");
                for route in outcome.voice {
                    assert_eq!(
                        (route.module, route.stream_id),
                        (Module::C, STREAM),
                        "{protocol}"
                    );
                    packets.extend(route.packets);
                }
            }
            assert_eq!(
                packets,
                client.station.forwarded(45),
                "{protocol} without {lost} headers"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_station_that_links_during_a_stream_gets_its_header() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let now = Instant::now();
        // DPlus members get the next copy, and DCS members each frame with it.
        let copies = match protocol {
            ProtocolKind::DExtra => 5,
            ProtocolKind::DPlus | ProtocolKind::Dcs => 0,
        };

        // The talker speaks the same protocol, or another one.
        for foreign_talker in [false, true] {
            let endpoint = open_endpoint(protocol)?;
            let socket = UdpSocket::bind(LOOPBACK).await?;
            let talker = Client::w1aw(&endpoint);
            let context = format!("{protocol}, other protocol: {foreign_talker}");
            if foreign_talker {
                let voice = VoicePacket::Header {
                    stream_id: STREAM,
                    header: talker.station.header(),
                };
                let mut event = foreign(voice);
                event.source.protocol = match protocol {
                    ProtocolKind::DPlus => ProtocolKind::Dcs,
                    ProtocolKind::DExtra | ProtocolKind::Dcs => ProtocolKind::DPlus,
                };
                endpoint.serve_foreign_voice(&socket, &event, now).await;
            } else {
                drop(talker.link(Module::C, now).await?);
                drop(talker.send(&talker.station.start(STREAM), now).await?);
                let outcome = talker.link(Module::C, now).await?;
                assert_eq!(
                    outcome.datagrams,
                    [talker.answer(true)],
                    "{context}: a talker that repeats its request"
                );
            }

            let listener = Client::n0call(&endpoint);
            let mut expected = vec![listener.answer(true)];
            expected.extend(vec![listener.gets(&talker.station.start(STREAM)); copies]);
            for request in ["first request", "repeated request"] {
                let outcome = listener.link(Module::C, now).await?;
                assert_eq!(outcome.datagrams, expected, "{context}: {request}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_station_gets_no_header_of_a_stream_that_it_cannot_hear() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
    let talker = Client::w1aw(&endpoint);
    let listener = Client::n0call(&endpoint);
    let now = Instant::now();
    drop(talker.link(Module::C, now).await?);
    drop(talker.send(&talker.station.start(STREAM), now).await?);
    let outcome = listener.link(Module::D, now).await?;
    assert_eq!(
        outcome.datagrams.len(),
        1,
        "the stream is on another module"
    );
    drop(listener.send(&listener.station.unlink(), now).await?);

    drop(talker.send(&talker.station.end(STREAM, 0), now).await?);
    let outcome = listener.link(Module::C, now).await?;
    assert_eq!(outcome.datagrams, [listener.answer(true)], "it has ended");
    Ok(())
}

#[tokio::test]
async fn a_dcs_stream_starts_with_its_first_packet_and_ends_with_its_mark() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::Dcs)?;
    let client = Client::w1aw(&endpoint);
    let now = Instant::now();
    drop(client.link(Module::C, now).await?);

    let first = client.send(&client.station.frame(STREAM, 0), now).await?;
    assert_eq!(
        first.events,
        [client.started(STREAM), client.frame(STREAM, 0)],
        "the first frame starts the stream"
    );

    let last = client.send(&client.station.end(STREAM, 1), now).await?;
    let ended = client.ended(STREAM, VoiceEndReason::Eot);
    assert_eq!(last.events, [ended], "the last packet is no frame");

    let next = client
        .send(&client.station.frame(OTHER_STREAM, 0), now)
        .await?;
    assert_eq!(
        next.events,
        [client.started(OTHER_STREAM), client.frame(OTHER_STREAM, 0)],
        "another stream can follow"
    );
    assert_eq!(
        forwarded(&next),
        Some((Module::C, OTHER_STREAM)),
        "and is heard"
    );
    Ok(())
}

#[tokio::test]
async fn the_station_that_starts_first_has_the_module() -> TestResult {
    for protocol in ProtocolKind::ALL {
        // Two streams of two stations, also if they have the same number.
        for second_stream in [STREAM, OTHER_STREAM] {
            let (sender, mut bus) = broadcast::channel(256);
            let endpoint = open_endpoint(protocol)?.with_voice_bus(sender);
            let first = Client::w1aw(&endpoint);
            let second = Client::n0call(&endpoint);
            let now = Instant::now();
            for client in [first, second] {
                drop(client.link(Module::C, now).await?);
            }

            let heard = Some((Module::C, STREAM));
            let start = first.send(&first.station.start(STREAM), now).await?;
            assert_eq!(forwarded(&start), heard, "{protocol}");
            assert_eq!(start.events, first.opening(STREAM), "{protocol}");
            for (packet, reported) in [
                (
                    second.station.start(second_stream),
                    vec![second.unheard(second_stream)],
                ),
                (second.station.frame(second_stream, 1), Vec::new()),
                (second.station.end(second_stream, 2), Vec::new()),
            ] {
                let outcome = second.send(&packet, now).await?;
                assert_eq!(outcome.events, reported, "{protocol}: reported once");
                assert_eq!(outcome.voice, [], "{protocol}: it is not heard");
            }
            let frame = first.send(&first.station.frame(STREAM, 1), now).await?;
            assert_eq!(forwarded(&frame), heard, "{protocol}");
            let end = first.send(&first.station.end(STREAM, 2), now).await?;
            assert_eq!(forwarded(&end), heard, "{protocol}");
            let ended = first.ended(STREAM, VoiceEndReason::Eot);
            assert_eq!(end.events, [ended], "{protocol}");
            while let Ok(event) = bus.try_recv() {
                assert_eq!(event.source.peer, first.peer, "{protocol}: {event:?}");
            }

            let start = second.station.start(second_stream);
            let outcome = second.send(&start, now).await?;
            assert_eq!(
                forwarded(&outcome),
                Some((Module::C, second_stream)),
                "{protocol}: the module is free again"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_station_that_began_too_early_is_heard_when_the_module_is_free() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let (sender, mut bus) = broadcast::channel(256);
        let endpoint = open_endpoint(protocol)?.with_voice_bus(sender);
        let first = Client::w1aw(&endpoint);
        let second = Client::n0call(&endpoint);
        let station = second.station;
        let now = Instant::now();
        for client in [first, second] {
            drop(client.link(Module::C, now).await?);
        }
        drop(first.send(&first.station.start(STREAM), now).await?);
        let header = station.start(OTHER_STREAM);
        let early = second.send(&header, now).await?;
        assert_eq!(early.events, [second.unheard(OTHER_STREAM)], "{protocol}");
        let early = second.send(&header, now).await?;
        assert_eq!(early.events, [], "{protocol}: the module is still taken");

        drop(first.send(&first.station.end(STREAM, 1), now).await?);
        while bus.try_recv().is_ok() {}
        let mut without_effect = vec![station.start(STREAM)];
        if protocol != ProtocolKind::Dcs {
            without_effect.push(station.frame(OTHER_STREAM, 1));
        }
        for packet in without_effect {
            // The header of another stream, and a frame without a header.
            let outcome = second.send(&packet, now).await?;
            let nothing = EndpointOutcome::default();
            assert_eq!(outcome, nothing, "{protocol}: {}", packet.escape_ascii());
        }

        let outcome = second.send(&header, now).await?;
        assert_eq!(outcome.events, second.opening(OTHER_STREAM), "{protocol}");
        let copies = station.header_copies().max(1);
        let route = VoiceRoute {
            module: Module::C,
            talker: second.peer,
            stream_id: OTHER_STREAM,
            packets: vec![header; copies],
        };
        assert_eq!(outcome.voice, [route], "{protocol}: it begins");
        assert_eq!(
            bus.try_recv()?.voice,
            VoicePacket::Header {
                stream_id: OTHER_STREAM,
                header: station.header(),
            },
            "{protocol}: the other protocols are told"
        );
        for (packet, reported) in [
            (
                station.frame(OTHER_STREAM, 2),
                second.frame(OTHER_STREAM, 2),
            ),
            (
                station.end(OTHER_STREAM, 3),
                second.ended(OTHER_STREAM, VoiceEndReason::Eot),
            ),
        ] {
            let outcome = second.send(&packet, now).await?;
            let heard = Some((Module::C, OTHER_STREAM));
            assert_eq!(forwarded(&outcome), heard, "{protocol}: {reported:?}");
            assert_eq!(outcome.events, [reported], "{protocol}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn voice_is_told_to_the_other_protocols() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let (sender, mut bus) = broadcast::channel(256);
        let endpoint = open_endpoint(protocol)?.with_voice_bus(sender);
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);
        assert!(bus.try_recv().is_err(), "{protocol}: a link is no voice");

        let mut voices = Vec::new();
        for packet in client.station.transmission(2) {
            drop(client.send(&packet, now).await?);
            while let Ok(event) = bus.try_recv() {
                let source = StreamSource {
                    protocol,
                    peer: client.peer,
                };
                assert_eq!((event.source, event.module), (source, Module::C), "origin");
                voices.push(event.voice);
            }
        }
        let frame = |seq| VoicePacket::Frame {
            stream_id: STREAM,
            header: None,
            seq,
            frame: Station::voice(seq),
        };
        let expected = [
            VoicePacket::Header {
                stream_id: STREAM,
                header: client.station.header(),
            },
            frame(0),
            frame(1),
            VoicePacket::End {
                stream_id: STREAM,
                seq: 0x42,
            },
        ];
        assert_eq!(voices, expected, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_client_that_may_only_listen_is_not_heard() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let (sender, mut bus) = broadcast::channel(256);
        let endpoint =
            ProtocolEndpoint::new(protocol, config().build()?, Arc::new(ReadOnlyAuthorizer))
                .with_voice_bus(sender);
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);

        let later = now + SECOND;
        for packet in client.station.transmission(2) {
            let outcome = client.send(&packet, later).await?;
            let dropped = ServerEvent::VoiceFromReadOnlyDropped {
                peer: client.peer,
                stream_id: STREAM,
            };
            let expected = EndpointOutcome {
                events: vec![dropped],
                ..EndpointOutcome::default()
            };
            assert_eq!(outcome, expected, "{protocol}: it is not told");
        }
        assert!(bus.try_recv().is_err(), "{protocol}");
        let state = endpoint.clients.session_state(&client.peer).await;
        assert_eq!(state, Some(ServerStateKind::Linked), "{protocol}");
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.access, AccessPolicy::ReadOnly, "{protocol}");
        assert_eq!(snapshot.last_heard, later, "{protocol}: it is alive");
    }
    Ok(())
}

#[tokio::test]
async fn a_client_that_asks_for_another_module_is_moved_there() -> TestResult {
    // DPlus requests do not name a module.
    for protocol in [ProtocolKind::DExtra, ProtocolKind::Dcs] {
        let authorizer = ScriptedAuthorizer::new();
        let endpoint = ProtocolEndpoint::new(
            protocol,
            config().build()?,
            Arc::<ScriptedAuthorizer>::clone(&authorizer),
        );
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);
        drop(client.send(&client.station.start(STREAM), now).await?);

        authorizer.decide(Ok(AccessPolicy::ReadOnly));
        let outcome = client.link(Module::D, now).await?;
        let expected = EndpointOutcome {
            events: vec![
                client.ended(STREAM, VoiceEndReason::LinkEnded),
                client.unlinked(UnlinkReason::Replaced),
                ServerEvent::ClientLinked {
                    peer: client.peer,
                    callsign: client.station.callsign.into(),
                    module: Module::D,
                },
            ],
            datagrams: vec![client.gets(b"W1AW    BDACK\0")],
            voice: vec![client.end_for_members(client.frames_at_start())],
        };
        assert_eq!(outcome, expected, "{protocol}");
        for (module, members) in [(Module::C, vec![]), (Module::D, vec![client.peer])] {
            assert_eq!(
                endpoint.clients.members_of_module(module).await,
                members,
                "{protocol}: members of module {module}"
            );
        }
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.access, AccessPolicy::ReadOnly, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_repeated_request_is_decided_again() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let authorizer = ScriptedAuthorizer::new();
        let endpoint = ProtocolEndpoint::new(
            protocol,
            config().build()?,
            Arc::<ScriptedAuthorizer>::clone(&authorizer),
        );
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);

        authorizer.decide(Ok(AccessPolicy::ReadOnly));
        let outcome = client.link(Module::C, now).await?;
        assert_eq!(outcome.datagrams, [client.answer(true)], "{protocol}");
        assert_eq!(outcome.events, [], "{protocol}: it is linked already");
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.access, AccessPolicy::ReadOnly, "{protocol}");

        authorizer.decide(Err(RejectReason::Busy));
        let outcome = client.link(Module::C, now).await?;
        assert_eq!(outcome.datagrams, [client.answer(false)], "{protocol}");
        assert_eq!(
            outcome.events,
            [
                client.unlinked(UnlinkReason::Refused),
                client.rejected(RejectReason::Busy)
            ],
            "{protocol}"
        );
        assert_eq!(endpoint.client_count().await, 0, "{protocol}: it is gone");
    }
    Ok(())
}

#[tokio::test]
async fn a_request_with_another_callsign_replaces_the_link() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let authorizer = ScriptedAuthorizer::new();
        let endpoint = ProtocolEndpoint::new(
            protocol,
            config().build()?,
            Arc::<ScriptedAuthorizer>::clone(&authorizer),
        );
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);

        authorizer.decide(Ok(AccessPolicy::ReadOnly));
        let renamed = Client {
            station: Station::new(protocol, *b"N0CALL "),
            ..client
        };
        let outcome = renamed.link(Module::C, now).await?;
        let expected = EndpointOutcome {
            events: vec![client.unlinked(UnlinkReason::Replaced), renamed.linked()],
            datagrams: vec![renamed.answer(true)],
            voice: Vec::new(),
        };
        assert_eq!(outcome, expected, "{protocol}");
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(
            (snapshot.client_callsign, snapshot.access),
            (
                Some(renamed.station.callsign.into()),
                AccessPolicy::ReadOnly
            ),
            "{protocol}: the authorizer has decided about the new callsign"
        );
        assert_eq!(endpoint.client_count().await, 1, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_station_is_told_and_has_no_session() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint =
            ProtocolEndpoint::new(protocol, config().build()?, Arc::new(DenyAllAuthorizer));
        let client = Client::w1aw(&endpoint);
        let outcome = client.link(Module::C, Instant::now()).await?;
        assert_eq!(outcome.datagrams, [client.answer(false)], "{protocol}");
        let [ServerEvent::ClientRejected { reason, .. }] = outcome.events.as_slice() else {
            return Err(format!("{protocol}: {:?}", outcome.events).into());
        };
        assert!(
            matches!(reason, RejectReason::Banned { .. }),
            "{protocol}: {reason:?}"
        );
        assert_eq!(
            outcome.events,
            [client.rejected(reason.clone())],
            "{protocol}"
        );
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn an_unknown_module_is_refused_without_asking_the_authorizer() -> TestResult {
    for protocol in [ProtocolKind::DExtra, ProtocolKind::Dcs] {
        let authorizer = ScriptedAuthorizer::new();
        let endpoint = ProtocolEndpoint::new(
            protocol,
            config().build()?,
            Arc::<ScriptedAuthorizer>::clone(&authorizer),
        );
        let client = Client::w1aw(&endpoint);
        let outcome = client.link(Module::E, Instant::now()).await?;
        let refusal = client.gets(b"W1AW    BENAK\0");
        assert_eq!(outcome.datagrams, [refusal], "{protocol}");
        let rejected = ServerEvent::ClientRejected {
            peer: client.peer,
            callsign: Some(client.station.callsign.into()),
            module: Some(Module::E),
            reason: RejectReason::UnknownModule,
        };
        assert_eq!(outcome.events, [rejected], "{protocol}");
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");
        assert_eq!(authorizer.requests.load(Ordering::SeqCst), 0, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn the_number_of_clients_is_limited() -> TestResult {
    let whole_endpoint = config().max_total_clients(1).build()?;
    let one_module = config().max_clients_per_module(1).build()?;
    for protocol in ProtocolKind::ALL {
        for (config, reason) in [
            (whole_endpoint.clone(), RejectReason::Busy),
            (one_module.clone(), RejectReason::MaxClients),
        ] {
            let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
            let first = Client::w1aw(&endpoint);
            let second = Client::n0call(&endpoint);
            let now = Instant::now();
            drop(first.link(Module::C, now).await?);

            let packets = second.station.link(Module::C);
            let mut refused = EndpointOutcome::default();
            for packet in &packets {
                refused = second.send(packet, now).await?;
                if !refused.events.is_empty() {
                    break;
                }
            }
            let context = format!("{protocol}, {reason:?}");
            assert_eq!(refused.datagrams, [second.answer(false)], "{context}");
            let rejected = if (protocol, &reason) == (ProtocolKind::DPlus, &RejectReason::Busy) {
                // The first request is refused, and it names nobody.
                ServerEvent::ClientRejected {
                    peer: second.peer,
                    callsign: None,
                    module: None,
                    reason,
                }
            } else {
                second.rejected(reason)
            };
            assert_eq!(refused.events, [rejected], "{context}");
            assert_eq!(second.snapshot().await, None, "{context}");

            let repeated = first.link(Module::C, now).await?;
            assert_eq!(repeated.datagrams, [first.answer(true)], "{context}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_full_module_leaves_the_others_open() -> TestResult {
    for protocol in [ProtocolKind::DExtra, ProtocolKind::Dcs] {
        let config = config().max_clients_per_module(1).build()?;
        let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
        let now = Instant::now();
        drop(Client::w1aw(&endpoint).link(Module::C, now).await?);
        let second = Client::n0call(&endpoint);
        drop(second.link(Module::D, now).await?);
        let snapshot = second.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.module, Some(Module::D), "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn concurrent_requests_cannot_exceed_the_limit() -> TestResult {
    let config = config().max_total_clients(1).build()?;
    let endpoint =
        ProtocolEndpoint::new(ProtocolKind::DExtra, config, Arc::new(AllowAllAuthorizer));
    let registry = endpoint.clients.hold_registry_for_test().await;
    let now = Instant::now();
    let first = Client::w1aw(&endpoint).link(Module::C, now);
    let second = Client::n0call(&endpoint).link(Module::C, now);
    tokio::pin!(first, second);
    std::future::poll_fn(|context| {
        assert!(
            first.as_mut().poll(context).is_pending(),
            "the first request waits for the clients"
        );
        assert!(
            second.as_mut().poll(context).is_pending(),
            "the second one waits for the first"
        );
        std::task::Poll::Ready(())
    })
    .await;
    drop(registry);
    let (first, second) = tokio::join!(first, second);
    assert_eq!(
        first?.events,
        [Client::w1aw(&endpoint).linked()],
        "the first request gets the only place"
    );
    assert_eq!(
        second?.events,
        [Client::n0call(&endpoint).rejected(RejectReason::Busy)],
        "the second one is refused"
    );
    assert_eq!(endpoint.client_count().await, 1, "one client is linked");
    Ok(())
}

#[tokio::test]
async fn a_client_gets_the_configured_number_of_frames() -> TestResult {
    let two = config().tx_rate_limit_frames_per_sec(FrameRate::new(2.0)?);
    for (config, burst) in [(two, 2), (config(), 60)] {
        let config = config.build()?;
        let endpoint =
            ProtocolEndpoint::new(ProtocolKind::DExtra, config, Arc::new(AllowAllAuthorizer));
        let client = Client::w1aw(&endpoint);
        let start = Instant::now();
        drop(client.link(Module::C, start).await?);
        for now in [start, start + SECOND] {
            for frame in 0..burst {
                assert!(
                    endpoint
                        .clients
                        .try_consume_tx_token(&client.peer, now)
                        .await,
                    "frame {frame} of {burst}"
                );
            }
            assert!(
                !endpoint
                    .clients
                    .try_consume_tx_token(&client.peer, now)
                    .await,
                "more than {burst} frames"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_silent_client_is_removed() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let timeout = 30 * SECOND;
        let config = config().keepalive_inactivity_timeout(timeout).build()?;
        let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
        let silent = Client::w1aw(&endpoint);
        let active = Client::n0call(&endpoint);
        let start = Instant::now();
        for client in [silent, active] {
            drop(client.link(Module::C, start).await?);
        }
        let poll = active.station.poll();
        drop(active.send(&poll, start + SECOND).await?);

        for (now, reported) in [
            (start + 29 * SECOND, Vec::new()),
            (start + timeout, vec![silent.unlinked(UnlinkReason::Silent)]),
            (start + timeout, Vec::new()),
        ] {
            let outcome = endpoint.handle_tick(now).await;
            assert_eq!(outcome.events, reported, "{protocol}: {:?}", now - start);
        }
        let members = endpoint.clients.members_of_module(Module::C).await;
        assert_eq!(members, [active.peer], "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn the_stream_of_a_station_ends_with_its_link() -> TestResult {
    for protocol in ProtocolKind::ALL {
        for reason in [
            UnlinkReason::Requested,
            UnlinkReason::Refused,
            UnlinkReason::Silent,
        ] {
            let timeout = 30 * SECOND;
            let config = config()
                .keepalive_inactivity_timeout(timeout)
                .voice_inactivity_timeout(2 * timeout)
                .build()?;
            let authorizer = ScriptedAuthorizer::new();
            let (sender, mut bus) = broadcast::channel(8);
            let endpoint = ProtocolEndpoint::new(
                protocol,
                config,
                Arc::<ScriptedAuthorizer>::clone(&authorizer),
            )
            .with_voice_bus(sender);
            let talker = Client::w1aw(&endpoint);
            let start = Instant::now();
            drop(talker.link(Module::C, start).await?);
            drop(talker.send(&talker.station.start(STREAM), start).await?);
            while bus.try_recv().is_ok() {}

            let mut outcome = match reason {
                UnlinkReason::Requested => {
                    let unlink = talker.station.unlink();
                    talker.send(&unlink, start).await?
                }
                UnlinkReason::Refused => {
                    authorizer.decide(Err(RejectReason::Busy));
                    let mut outcome = talker.link(Module::C, start).await?;
                    let rejected = Some(talker.rejected(RejectReason::Busy));
                    assert_eq!(outcome.events.pop(), rejected, "{protocol}: comes last");
                    authorizer.decide(Ok(AccessPolicy::ReadWrite));
                    outcome
                }
                _ => endpoint.handle_tick(start + timeout).await,
            };
            outcome.datagrams.clear();
            let frames = talker.frames_at_start();
            let expected = EndpointOutcome {
                events: vec![
                    talker.ended(STREAM, VoiceEndReason::LinkEnded),
                    talker.unlinked(reason),
                ],
                datagrams: Vec::new(),
                voice: vec![talker.end_for_members(frames)],
            };
            assert_eq!(outcome, expected, "{protocol}: {reason}");
            let end = CrossProtocolEvent {
                source: endpoint.source(talker.peer),
                module: Module::C,
                header: talker.station.header(),
                voice: VoicePacket::End {
                    stream_id: STREAM,
                    seq: 0x40 | frames,
                },
            };
            assert_eq!(bus.try_recv()?, end, "{protocol}: the others are told");
            assert!(bus.try_recv().is_err(), "{protocol}: they are told once");

            let next = Client::n0call(&endpoint);
            drop(next.link(Module::C, start).await?);
            let outcome = next.send(&next.station.start(STREAM), start).await?;
            assert_eq!(
                outcome.events,
                next.opening(STREAM),
                "{protocol}: the module is free, {reason}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_stream_without_an_end_frees_its_module() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let timeout = Duration::from_secs(5);
        let config = config().voice_inactivity_timeout(timeout).build()?;
        let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
        let first = Client::w1aw(&endpoint);
        let second = Client::n0call(&endpoint);
        let start = Instant::now();
        for client in [first, second] {
            drop(client.link(Module::C, start).await?);
        }
        drop(first.send(&first.station.start(STREAM), start).await?);
        let last = start + SECOND;
        drop(first.send(&first.station.frame(STREAM, 1), last).await?);

        let tick = endpoint.handle_tick(start + timeout).await;
        assert_eq!(tick.events, [], "{protocol}: too early");
        let frame = first.station.frame(STREAM, 2);
        let outcome = first.send(&frame, last).await?;
        assert_eq!(
            forwarded(&outcome),
            Some((Module::C, STREAM)),
            "{protocol}: too early"
        );

        let tick = endpoint.handle_tick(last + timeout).await;
        let stalled = first.ended(STREAM, VoiceEndReason::Inactivity);
        assert_eq!(tick.events, [stalled], "{protocol}: the end is reported");
        let end = first.end_for_members(first.frames_at_start() + 2);
        assert_eq!(tick.voice, [end], "{protocol}: the members get it");
        if protocol != ProtocolKind::Dcs {
            // A DCS frame has the header, which starts the stream again.
            let outcome = first.send(&first.station.frame(STREAM, 3), last).await?;
            assert_eq!(
                outcome,
                EndpointOutcome::default(),
                "{protocol}: it is over"
            );
        }
        let tick = endpoint.handle_tick(last + 2 * timeout).await;
        assert_eq!(
            (tick.events, tick.voice),
            (vec![], vec![]),
            "{protocol}: once"
        );
        let begin = second.station.start(OTHER_STREAM);
        let outcome = second.send(&begin, last + timeout).await?;
        assert_eq!(
            forwarded(&outcome),
            Some((Module::C, OTHER_STREAM)),
            "{protocol}: the next station can talk"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_stream_that_stalled_begins_again_with_its_header() -> TestResult {
    // Shorter than the silence after which a session gives up its stream.
    let timeout = SECOND;
    for protocol in ProtocolKind::ALL {
        let config = config().voice_inactivity_timeout(timeout).build()?;
        let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
        let client = Client::w1aw(&endpoint);
        let start = Instant::now();
        drop(client.link(Module::C, start).await?);
        let header = client.station.start(STREAM);
        drop(client.send(&header, start).await?);

        let later = start + timeout;
        let tick = endpoint.handle_tick(later).await;
        let stalled = client.ended(STREAM, VoiceEndReason::Inactivity);
        assert_eq!(tick.events, [stalled], "{protocol}: it has stopped");
        let outcome = client.send(&header, later).await?;
        assert_eq!(outcome.events, client.opening(STREAM), "{protocol}");
        let heard = Some((Module::C, STREAM));
        assert_eq!(forwarded(&outcome), heard, "{protocol}: it goes on");
    }
    Ok(())
}

#[tokio::test]
async fn a_station_can_talk_again_after_a_stream_without_an_end() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let client = Client::w1aw(&endpoint);
        let station = client.station;
        let start = Instant::now();
        drop(client.link(Module::C, start).await?);
        drop(client.send(&station.start(STREAM), start).await?);

        let now = start + Duration::from_millis(500);
        let mut opening = vec![client.ended(STREAM, VoiceEndReason::Inactivity)];
        opening.extend(client.opening(OTHER_STREAM));
        let end = client.end_for_members(client.frames_at_start());
        for (packet, reported, end_before) in [
            (station.start(OTHER_STREAM), opening, Some(end)),
            (
                station.frame(OTHER_STREAM, 1),
                vec![client.frame(OTHER_STREAM, 1)],
                None,
            ),
            (
                station.end(OTHER_STREAM, 2),
                vec![client.ended(OTHER_STREAM, VoiceEndReason::Eot)],
                None,
            ),
        ] {
            let mut outcome = client.send(&packet, now).await?;
            assert_eq!(
                forwarded(&outcome),
                Some((Module::C, OTHER_STREAM)),
                "{protocol}: the module waits for its other members only"
            );
            assert_eq!(outcome.events, reported, "{protocol}");
            let _own = outcome.voice.pop();
            let end_before: Vec<_> = end_before.into_iter().collect();
            assert_eq!(
                outcome.voice, end_before,
                "{protocol}: the end of the first"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_linked_client_gets_one_keepalive_in_each_interval() -> TestResult {
    let interval = Duration::from_secs(10);
    for (protocol, expected) in [
        (ProtocolKind::DPlus, b"\x03\x60\0".as_slice()),
        (ProtocolKind::DExtra, b"REF030  \0"),
        (ProtocolKind::Dcs, b"REF030 C W1AW   BB\x0A\0\x20\x20"),
    ] {
        let config = config().keepalive_interval(interval).build()?;
        let endpoint = ProtocolEndpoint::new(protocol, config, Arc::new(AllowAllAuthorizer));
        let first = Client::w1aw(&endpoint);
        let second = Client::new(&endpoint, *b"W1AW   ", 40002);
        let start = Instant::now();
        for client in [first, second] {
            drop(client.link(Module::C, start).await?);
        }
        for (now, due) in [
            (start, true),
            (start + SECOND, false),
            (start + interval, true),
            (start + interval + SECOND, false),
        ] {
            let mut outcome = endpoint.handle_tick(now).await;
            outcome.datagrams.sort_by_key(|datagram| datagram.dst);
            let expected = if due {
                vec![first.gets(expected), second.gets(expected)]
            } else {
                Vec::new()
            };
            let context = format!("{protocol}, {:?}", now - start);
            assert_eq!(outcome.datagrams, expected, "{context}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn voice_goes_to_every_other_member_once() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let socket = UdpSocket::bind(LOOPBACK).await?;
        let listener = UdpSocket::bind(LOOPBACK).await?;
        let talker = UdpSocket::bind(LOOPBACK).await?;
        let other_module = UdpSocket::bind(LOOPBACK).await?;
        let now = Instant::now();
        for (address, module) in [
            (listener.local_addr()?, Module::C),
            (talker.local_addr()?, Module::C),
            (other_module.local_addr()?, Module::D),
        ] {
            let client = Client::new(&endpoint, *b"W1AW   ", address.port());
            if (protocol, module) != (ProtocolKind::DPlus, Module::D) {
                drop(client.link(module, now).await?);
            }
        }
        let station = Station::new(protocol, *b"W1AW   ");
        for packet in station.transmission(25) {
            endpoint
                .serve_datagram(&socket, &packet, talker.local_addr()?, now)
                .await;
        }
        assert_receives(&listener, &station.forwarded(25)).await?;
        assert_receives(&talker, &[]).await?;
        assert_receives(&other_module, &[]).await?;
    }
    Ok(())
}

#[tokio::test]
async fn voice_of_the_other_protocols_is_translated() -> TestResult {
    for source in ProtocolKind::ALL {
        for target in ProtocolKind::ALL {
            let (sender, mut bus) = broadcast::channel(256);
            let talker_endpoint = open_endpoint(source)?.with_voice_bus(sender);
            let talker = Client::w1aw(&talker_endpoint);
            let now = Instant::now();
            drop(talker.link(Module::C, now).await?);

            let endpoint = open_endpoint(target)?;
            let socket = UdpSocket::bind(LOOPBACK).await?;
            let listener = UdpSocket::bind(LOOPBACK).await?;
            let port = listener.local_addr()?.port();
            let client = Client::new(&endpoint, *b"N0CALL ", port);
            drop(client.link(Module::C, now).await?);

            for packet in talker.station.transmission(25) {
                drop(talker.send(&packet, now).await?);
                while let Ok(event) = bus.try_recv() {
                    endpoint.serve_foreign_voice(&socket, &event, now).await;
                }
            }
            let expected = if source == target {
                // The endpoint of the talker has sent it already.
                Vec::new()
            } else {
                Station::new(target, *b"W1AW   ").forwarded(25)
            };
            assert_receives(&listener, &expected)
                .await
                .map_err(|error| format!("{source} to {target}: {error}"))?;
        }
    }
    Ok(())
}

/// Part of a stream that a `DPlus` station sends to module C.
fn foreign(voice: VoicePacket) -> CrossProtocolEvent {
    CrossProtocolEvent {
        source: StreamSource {
            protocol: ProtocolKind::DPlus,
            peer: SocketAddr::new(LOOPBACK.ip(), 40009),
        },
        module: Module::C,
        header: voice.header().unwrap_or_else(foreign_header),
        voice,
    }
}

fn foreign_header() -> DstarHeader {
    Station::new(ProtocolKind::DPlus, *b"N0CALL ").header()
}

#[tokio::test]
async fn a_foreign_stream_has_the_module_like_a_local_one() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
    let socket = UdpSocket::bind(LOOPBACK).await?;
    let client = Client::w1aw(&endpoint);
    let now = Instant::now();
    drop(client.link(Module::C, now).await?);

    let start = foreign(VoicePacket::Header {
        stream_id: OTHER_STREAM,
        header: foreign_header(),
    });
    endpoint.serve_foreign_voice(&socket, &start, now).await;
    for packet in client.station.transmission(1) {
        let outcome = client.send(&packet, now).await?;
        assert_eq!(outcome.voice, [], "the module is taken");
    }
    let end = foreign(VoicePacket::End {
        stream_id: OTHER_STREAM,
        seq: 0x40,
    });
    endpoint.serve_foreign_voice(&socket, &end, now).await;
    let outcome = client.send(&client.station.start(STREAM), now).await?;
    let heard = Some((Module::C, STREAM));
    assert_eq!(forwarded(&outcome), heard, "the module is free again");
    drop(client.send(&client.station.end(STREAM, 0), now).await?);

    // This one stops without an end.
    endpoint.serve_foreign_voice(&socket, &start, now).await;
    let later = now + 2 * SECOND;
    let tick = endpoint.handle_tick(later).await;
    assert_eq!(tick.events, [], "the endpoint of its protocol reports that");
    let end = VoiceRoute {
        module: Module::C,
        talker: start.source.peer,
        stream_id: OTHER_STREAM,
        packets: vec![client.station.end(OTHER_STREAM, 0)],
    };
    assert_eq!(tick.voice, [end], "the members here get an end");
    let outcome = client.send(&client.station.start(STREAM), later).await?;
    assert_eq!(forwarded(&outcome), heard, "the module is free again");
    Ok(())
}

#[tokio::test]
async fn a_foreign_stream_that_began_too_early_is_heard_when_the_module_is_free() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
    let socket = UdpSocket::bind(LOOPBACK).await?;
    let listener = UdpSocket::bind(LOOPBACK).await?;
    let now = Instant::now();
    let talker = Client::w1aw(&endpoint);
    let port = listener.local_addr()?.port();
    let member = Client::new(&endpoint, *b"N0CALL ", port);
    for client in [talker, member] {
        drop(client.link(Module::C, now).await?);
    }
    let stream_id = OTHER_STREAM;
    let frame = |seq| {
        foreign(VoicePacket::Frame {
            stream_id,
            header: None,
            seq,
            frame: Station::voice(seq),
        })
    };

    drop(talker.send(&talker.station.start(STREAM), now).await?);
    let header = foreign_header();
    for event in [foreign(VoicePacket::Header { stream_id, header }), frame(0)] {
        endpoint.serve_foreign_voice(&socket, &event, now).await;
    }
    drop(talker.send(&talker.station.end(STREAM, 0), now).await?);
    let end = foreign(VoicePacket::End {
        stream_id,
        seq: 0x43,
    });
    // A second end starts nothing.
    for event in [frame(1), frame(2), end, end] {
        endpoint.serve_foreign_voice(&socket, &event, now).await;
    }

    let source = Station::new(ProtocolKind::DExtra, *b"N0CALL ");
    let mut expected = vec![source.start(stream_id); source.header_copies()];
    expected.extend([1, 2].map(|index| source.frame(stream_id, index)));
    expected.push(source.end(stream_id, 3));
    assert_receives(&listener, &expected).await
}

#[tokio::test]
async fn local_and_foreign_voice_share_the_budget_of_a_client() -> TestResult {
    // One frame in 1000 seconds.
    let config = config()
        .tx_rate_limit_frames_per_sec(FrameRate::new(0.001)?)
        .build()?;
    let endpoint =
        ProtocolEndpoint::new(ProtocolKind::DExtra, config, Arc::new(AllowAllAuthorizer));
    let socket = UdpSocket::bind(LOOPBACK).await?;
    let listener = UdpSocket::bind(LOOPBACK).await?;
    let now = Instant::now();
    let talker = Client::w1aw(&endpoint);
    let port = listener.local_addr()?.port();
    let member = Client::new(&endpoint, *b"N0CALL ", port);
    for client in [talker, member] {
        drop(client.link(Module::C, now).await?);
    }
    let start = talker.station.start(STREAM);
    for packet in [&start, &talker.station.end(STREAM, 0)] {
        endpoint
            .serve_datagram(&socket, packet, talker.peer, now)
            .await;
    }
    let foreign = foreign(VoicePacket::Header {
        stream_id: OTHER_STREAM,
        header: foreign_header(),
    });
    endpoint.serve_foreign_voice(&socket, &foreign, now).await;
    assert_receives(&listener, &[start]).await
}

#[tokio::test]
async fn a_client_that_cannot_be_reached_is_removed() -> TestResult {
    let (sender, mut events) = broadcast::channel(8);
    let endpoint = open_endpoint(ProtocolKind::DExtra)?.with_events(sender);
    // A socket for IPv4 cannot send to this address.
    let socket = UdpSocket::bind(LOOPBACK).await?;
    let client = Client {
        peer: SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 40001),
        ..Client::w1aw(&endpoint)
    };
    let now = Instant::now();
    drop(client.link(Module::C, now).await?);
    let poll = client.station.poll();
    for failures in 1..5 {
        endpoint
            .serve_datagram(&socket, &poll, client.peer, now)
            .await;
        let snapshot = client.snapshot().await.ok_or("removed too early")?;
        assert_eq!(snapshot.send_failure_count, failures, "failures");
    }
    endpoint
        .serve_datagram(&socket, &poll, client.peer, now)
        .await;
    assert_eq!(client.snapshot().await, None, "after five failures");
    let unlinked = ReflectorEvent {
        protocol: ProtocolKind::DExtra,
        event: client.unlinked(UnlinkReason::Unreachable),
    };
    assert_eq!(events.try_recv()?, unlinked, "the program learns it");
    assert!(events.try_recv().is_err(), "it learns it once");
    Ok(())
}

/// A socket that has just learned that the port at the address is closed.
async fn refused_socket() -> Result<(UdpSocket, SocketAddr), Box<dyn std::error::Error>> {
    let closed = UdpSocket::bind(LOOPBACK).await?.local_addr()?;
    let socket = UdpSocket::bind(LOOPBACK).await?;
    // macOS tells only a connected socket.
    socket.connect(closed).await?;
    let _sent = socket.send(b"W1AW").await?;
    let _told = tokio::time::timeout(SECOND / 10, socket.readable()).await;
    Ok((socket, closed))
}

#[tokio::test]
async fn a_station_that_closes_its_port_does_not_stop_the_endpoint() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
    let (socket, closed) = refused_socket().await?;
    let (stop, stopped) = watch::channel(false);
    let serving = async { TestResult::Ok(endpoint.run(&socket, stopped).await?) };
    let linking = async {
        let station = UdpSocket::bind(closed).await?;
        let _sent = station
            .send_to(b"W1AW    BC\0", socket.local_addr()?)
            .await?;
        while endpoint.client_count().await == 0 {
            tokio::task::yield_now().await;
        }
        stop.send(true)?;
        TestResult::Ok(())
    };
    let both = async { tokio::try_join!(serving, linking) };
    let ((), ()) = tokio::time::timeout(5 * SECOND, both).await??;
    Ok(())
}

#[test]
fn the_shortest_duration_sets_the_time_between_sweeps() -> TestResult {
    let period = |keepalive, silent_client, silent_stream| {
        let config = config()
            .keepalive_interval(keepalive)
            .keepalive_inactivity_timeout(silent_client)
            .voice_inactivity_timeout(silent_stream)
            .build();
        config.map(|config| sweep_period(&config))
    };
    let least = Duration::from_millis(100);
    for (keepalive, silent_client, silent_stream, expected) in [
        (3 * SECOND, 30 * SECOND, 5 * SECOND, 3 * SECOND),
        (60 * SECOND, 30 * SECOND, 2 * SECOND, 2 * SECOND),
        (60 * SECOND, 4 * SECOND, 5 * SECOND, 4 * SECOND),
        (Duration::ZERO, 30 * SECOND, 2 * SECOND, least),
    ] {
        assert_eq!(
            period(keepalive, silent_client, silent_stream)?,
            expected,
            "keepalive {keepalive:?}, client {silent_client:?}, stream {silent_stream:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_endpoint_has_one_driver_at_a_time() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
    let socket = UdpSocket::bind(LOOPBACK).await?;
    let (stop, stopped) = watch::channel(false);
    let first = endpoint.run(&socket, stopped.clone());
    let test = async {
        let client = UdpSocket::bind(LOOPBACK).await?;
        let _sent = client
            .send_to(b"W1AW    BC\0", socket.local_addr()?)
            .await?;
        assert_receives(&client, &[b"W1AW    BCACK\0".to_vec()]).await?;
        let second = endpoint.run(&socket, stopped).await;
        assert!(
            matches!(second, Err(ReflectorError::AlreadyRunning)),
            "{second:?}"
        );
        stop.send(true)?;
        TestResult::Ok(())
    };
    let (first, test) =
        tokio::time::timeout(5 * SECOND, async { tokio::join!(first, test) }).await?;
    test?;
    first?;
    Ok(())
}
