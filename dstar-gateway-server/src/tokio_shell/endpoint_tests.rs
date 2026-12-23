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
use crate::reflector::{
    AllowAllAuthorizer, DenyAllAuthorizer, ReadOnlyAuthorizer, ReflectorConfigBuilder,
};
use crate::{DEFAULT_TX_BUDGET_REFILL_PER_SEC, FrameRate};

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

    /// Answer to a request to link module C.
    fn answer(self, accepted: bool) -> (Vec<u8>, SocketAddr) {
        let packet = match (self.station.protocol, accepted) {
            (ProtocolKind::DPlus, true) => b"\x08\xC0\x04\0OKRW".to_vec(),
            (ProtocolKind::DPlus, false) => b"\x08\xC0\x04\0BUSY".to_vec(),
            (_, accepted) => {
                let word = if accepted { b"ACK\0" } else { b"NAK\0" };
                let callsign = Callsign::from(self.station.callsign);
                [callsign.as_bytes().as_slice(), b"BC", word].concat()
            }
        };
        (packet, self.peer)
    }

    fn linked(self) -> ServerEvent {
        ServerEvent::ClientLinked {
            peer: self.peer,
            callsign: self.station.callsign.into(),
            module: Module::C,
        }
    }

    const fn rejected(self, reason: RejectReason) -> ServerEvent {
        ServerEvent::ClientRejected {
            peer: self.peer,
            reason,
        }
    }

    async fn snapshot(self) -> Option<ClientSnapshot> {
        let clients = self.endpoint.clients_snapshot().await;
        clients.into_iter().find(|client| client.peer == self.peer)
    }
}

/// Route of a voice packet to the members of module C.
const fn route(stream_id: StreamId) -> VoiceRoute {
    VoiceRoute {
        module: Module::C,
        stream_id,
        repeated_header: None,
    }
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
        assert_eq!(outcome.replies, [client.answer(true)], "{protocol}");
        assert_eq!(outcome.events, [client.linked()], "{protocol}");
        assert_eq!(outcome.voice_route, None, "{protocol}");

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
    assert_eq!(
        outcome.replies,
        [(first.to_vec(), client.peer)],
        "the packet is returned"
    );
    assert!(outcome.events.is_empty(), "{:?}", outcome.events);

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
    assert!(
        endpoint.handle_tick(now).await.is_empty(),
        "a client without a link gets no keepalive"
    );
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
        let unlinked = ServerEvent::ClientUnlinked { peer: client.peer };
        assert_eq!(outcome.events, [unlinked], "{protocol}");
        assert_eq!(endpoint.client_count().await, 0, "{protocol}");
        let members = endpoint.clients.members_of_module(Module::C).await;
        assert!(members.is_empty(), "{protocol}: {members:?}");

        let outcome = client.link(Module::C, now).await?;
        assert_eq!(outcome.replies, [client.answer(true)], "{protocol}");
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
            let EndpointOutcome {
                replies,
                events,
                voice_route,
            } = outcome;
            assert!(replies.is_empty(), "{protocol}: {datagram:?}");
            assert!(events.is_empty(), "{protocol}: {datagram:?}");
            assert_eq!(voice_route, None, "{protocol}: {datagram:?}");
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
        assert!(outcome.replies.is_empty(), "{protocol}: it is not answered");
        assert!(
            outcome.events.is_empty(),
            "{protocol}: {:?}",
            outcome.events
        );
        assert_eq!(outcome.voice_route, None, "{protocol}: it is no voice");
        let after = ClientSnapshot {
            last_heard: now + SECOND,
            ..before
        };
        assert_eq!(client.snapshot().await, Some(after), "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_header_is_repeated_during_a_stream_except_for_dcs() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint = open_endpoint(protocol)?;
        let client = Client::w1aw(&endpoint);
        let now = Instant::now();
        drop(client.link(Module::C, now).await?);

        let mut forwarded = Vec::new();
        for packet in client.station.transmission(45) {
            let outcome = client.send(&packet, now).await?;
            assert!(outcome.replies.is_empty(), "{protocol}");
            let route = outcome.voice_route.ok_or("voice without a route")?;
            assert_eq!(
                (route.module, route.stream_id),
                (Module::C, STREAM),
                "{protocol}"
            );
            forwarded.push(packet);
            forwarded.extend(route.repeated_header);
        }
        assert_eq!(forwarded, client.station.forwarded(45), "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_dcs_stream_starts_with_its_first_packet_and_ends_with_its_mark() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::Dcs)?;
    let client = Client::w1aw(&endpoint);
    let now = Instant::now();
    drop(client.link(Module::C, now).await?);
    let peer = client.peer;
    let started = |stream_id| ServerEvent::ClientStreamStarted {
        peer,
        stream_id,
        header: client.station.header(),
    };
    let frame = |stream_id, seq, frame| ServerEvent::ClientStreamFrame {
        peer,
        stream_id,
        seq,
        frame,
    };

    let first = client.send(&client.station.frame(STREAM, 0), now).await?;
    let voice = Station::voice(0);
    assert_eq!(
        first.events,
        [started(STREAM), frame(STREAM, 0, voice)],
        "the first frame starts the stream"
    );

    let last = client.send(&client.station.end(STREAM, 1), now).await?;
    let ended = ServerEvent::ClientStreamEnded {
        peer,
        stream_id: STREAM,
        seq: 0x41,
    };
    assert_eq!(last.events, [ended], "the last packet is no frame");

    let next = client
        .send(&client.station.frame(OTHER_STREAM, 0), now)
        .await?;
    assert_eq!(
        next.events,
        [started(OTHER_STREAM), frame(OTHER_STREAM, 0, voice)],
        "another stream can follow"
    );
    let route = Some(route(OTHER_STREAM));
    assert_eq!(next.voice_route, route, "and is heard");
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

            let start = first.send(&first.station.start(STREAM), now).await?;
            assert_eq!(start.voice_route, Some(route(STREAM)), "{protocol}");
            for packet in [
                second.station.start(second_stream),
                second.station.frame(second_stream, 1),
                second.station.end(second_stream, 2),
            ] {
                let outcome = second.send(&packet, now).await?;
                assert!(!outcome.events.is_empty(), "{protocol}: it is reported");
                assert_eq!(outcome.voice_route, None, "{protocol}: it is not heard");
            }
            let frame = first.send(&first.station.frame(STREAM, 1), now).await?;
            assert_eq!(frame.voice_route, Some(route(STREAM)), "{protocol}");
            let end = first.send(&first.station.end(STREAM, 2), now).await?;
            assert_eq!(end.voice_route, Some(route(STREAM)), "{protocol}");
            while let Ok(event) = bus.try_recv() {
                assert_eq!(event.source.peer, first.peer, "{protocol}: {event:?}");
            }

            let start = second.station.start(second_stream);
            let outcome = second.send(&start, now).await?;
            assert_eq!(
                outcome.voice_route,
                Some(route(second_stream)),
                "{protocol}: the module is free again"
            );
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
            assert_eq!(outcome.events, [dropped], "{protocol}");
            assert_eq!(outcome.voice_route, None, "{protocol}");
            assert!(outcome.replies.is_empty(), "{protocol}: it is not told");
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
async fn a_client_has_to_unlink_before_it_changes_its_module() -> TestResult {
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
        let before = client.snapshot().await;

        authorizer.decide(Ok(AccessPolicy::ReadOnly));
        let outcome = client.link(Module::D, now).await?;
        assert!(outcome.replies.is_empty(), "{protocol}");
        assert!(outcome.events.is_empty(), "{protocol}");
        assert_eq!(client.snapshot().await, before, "{protocol}");
        let members = endpoint.clients.members_of_module(Module::D).await;
        assert!(members.is_empty(), "{protocol}: {members:?}");

        drop(client.send(&client.station.unlink(), now).await?);
        let outcome = client.link(Module::D, now).await?;
        assert_eq!(outcome.replies.len(), 1, "{protocol}");
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.module, Some(Module::D), "{protocol}");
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
        assert_eq!(outcome.replies, [client.answer(true)], "{protocol}");
        assert_eq!(outcome.events, [client.linked()], "{protocol}");
        let snapshot = client.snapshot().await.ok_or("no client")?;
        assert_eq!(snapshot.access, AccessPolicy::ReadOnly, "{protocol}");

        authorizer.decide(Err(RejectReason::Busy));
        let outcome = client.link(Module::C, now).await?;
        assert_eq!(outcome.replies, [client.answer(false)], "{protocol}");
        assert_eq!(
            outcome.events,
            [client.rejected(RejectReason::Busy)],
            "{protocol}"
        );
        assert_eq!(endpoint.client_count().await, 0, "{protocol}: it is gone");
    }
    Ok(())
}

#[tokio::test]
async fn a_dplus_client_cannot_change_its_callsign() -> TestResult {
    let authorizer = ScriptedAuthorizer::new();
    let endpoint = ProtocolEndpoint::new(
        ProtocolKind::DPlus,
        config().build()?,
        Arc::<ScriptedAuthorizer>::clone(&authorizer),
    );
    let client = Client::w1aw(&endpoint);
    let now = Instant::now();
    drop(client.link(Module::C, now).await?);
    let before = client.snapshot().await;

    authorizer.decide(Ok(AccessPolicy::ReadOnly));
    let renamed = Client {
        station: Station::new(ProtocolKind::DPlus, *b"N0CALL "),
        ..client
    };
    let outcome = renamed.link(Module::C, now).await?;
    assert_eq!(outcome.replies, [client.answer(false)], "it is refused");
    assert!(outcome.events.is_empty(), "{:?}", outcome.events);
    assert_eq!(client.snapshot().await, before, "the access stays as well");
    Ok(())
}

#[tokio::test]
async fn a_refused_station_is_told_and_has_no_session() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let endpoint =
            ProtocolEndpoint::new(protocol, config().build()?, Arc::new(DenyAllAuthorizer));
        let client = Client::w1aw(&endpoint);
        let outcome = client.link(Module::C, Instant::now()).await?;
        assert_eq!(outcome.replies, [client.answer(false)], "{protocol}");
        assert!(
            matches!(
                outcome.events.as_slice(),
                [ServerEvent::ClientRejected { peer, reason: RejectReason::Banned { .. } }]
                    if *peer == client.peer
            ),
            "{protocol}: {:?}",
            outcome.events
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
        assert_eq!(
            outcome.replies,
            [(b"W1AW    BENAK\0".to_vec(), client.peer)],
            "{protocol}"
        );
        assert_eq!(
            outcome.events,
            [client.rejected(RejectReason::UnknownModule)],
            "{protocol}"
        );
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
            assert_eq!(refused.replies, [second.answer(false)], "{context}");
            assert_eq!(refused.events, [second.rejected(reason)], "{context}");
            assert_eq!(second.snapshot().await, None, "{context}");

            let repeated = first.link(Module::C, now).await?;
            assert_eq!(repeated.replies, [first.answer(true)], "{context}");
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
    for (rate, burst) in [
        (FrameRate::new(2.0)?, 2),
        (DEFAULT_TX_BUDGET_REFILL_PER_SEC, 60),
    ] {
        let config = config().tx_rate_limit_frames_per_sec(rate).build()?;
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
async fn a_silent_client_is_evicted_and_reported_with_the_next_outcome() -> TestResult {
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

        drop(endpoint.handle_tick(start + 29 * SECOND).await);
        assert_eq!(endpoint.client_count().await, 2, "{protocol}: too early");
        drop(endpoint.handle_tick(start + timeout).await);
        let members = endpoint.clients.members_of_module(Module::C).await;
        assert_eq!(members, [active.peer], "{protocol}");

        // The datagram of a stranger has no other result.
        let stranger = Client::new(&endpoint, *b"W1AW   ", 40003);
        let outcome = stranger.send(b"?", start + timeout).await?;
        assert!(
            matches!(
                outcome.events.as_slice(),
                [ServerEvent::ClientEvicted { peer, .. }] if *peer == silent.peer
            ),
            "{protocol}: {:?}",
            outcome.events
        );
        let outcome = active.send(&poll, start + timeout).await?;
        assert!(outcome.events.is_empty(), "{protocol}: reported once");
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

        drop(endpoint.handle_tick(start + timeout).await);
        let frame = first.station.frame(STREAM, 2);
        let outcome = first.send(&frame, last).await?;
        assert_eq!(
            outcome.voice_route,
            Some(route(STREAM)),
            "{protocol}: too early"
        );

        drop(endpoint.handle_tick(last + timeout).await);
        let outcome = first.send(&first.station.frame(STREAM, 3), last).await?;
        assert_eq!(outcome.voice_route, None, "{protocol}: it is over");
        let begin = second.station.start(OTHER_STREAM);
        let outcome = second.send(&begin, last + timeout).await?;
        assert_eq!(
            outcome.voice_route,
            Some(route(OTHER_STREAM)),
            "{protocol}: the next station can talk"
        );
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
        for packet in [
            station.start(OTHER_STREAM),
            station.frame(OTHER_STREAM, 1),
            station.end(OTHER_STREAM, 2),
        ] {
            let outcome = client.send(&packet, now).await?;
            assert_eq!(
                outcome.voice_route,
                Some(route(OTHER_STREAM)),
                "{protocol}: the module waits for its other members only"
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
            let mut packets = endpoint.handle_tick(now).await;
            packets.sort_by_key(|(_, peer)| *peer);
            let expected = if due {
                vec![
                    (expected.to_vec(), first.peer),
                    (expected.to_vec(), second.peer),
                ]
            } else {
                Vec::new()
            };
            assert_eq!(packets, expected, "{protocol}, {:?}", now - start);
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

/// Start or end of a stream that a `DPlus` station sends to module C.
const fn foreign(voice: VoicePacket) -> CrossProtocolEvent {
    CrossProtocolEvent {
        source: StreamSource {
            protocol: ProtocolKind::DPlus,
            peer: SocketAddr::new(LOOPBACK.ip(), 40009),
        },
        module: Module::C,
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
        assert_eq!(outcome.voice_route, None, "the module is taken");
    }
    let end = foreign(VoicePacket::End {
        stream_id: OTHER_STREAM,
        seq: 0x40,
    });
    endpoint.serve_foreign_voice(&socket, &end, now).await;
    let outcome = client.send(&client.station.start(STREAM), now).await?;
    let route = Some(route(STREAM));
    assert_eq!(outcome.voice_route, route, "the module is free again");
    Ok(())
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
async fn a_client_that_cannot_be_reached_is_evicted() -> TestResult {
    let endpoint = open_endpoint(ProtocolKind::DExtra)?;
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
        let snapshot = client.snapshot().await.ok_or("evicted too early")?;
        assert_eq!(snapshot.send_failure_count, failures, "failures");
    }
    endpoint
        .serve_datagram(&socket, &poll, client.peer, now)
        .await;
    assert_eq!(client.snapshot().await, None, "after five failures");
    let outcome = client.send(&poll, now).await?;
    assert!(
        matches!(
            outcome.events.as_slice(),
            [ServerEvent::ClientEvicted { peer, .. }] if *peer == client.peer
        ),
        "{:?}",
        outcome.events
    );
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
