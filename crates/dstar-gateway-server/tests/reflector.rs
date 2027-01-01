//! A running reflector and its clients on loopback sockets.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use dstar_gateway_core::session::client::VoiceEndReason;
use dstar_gateway_core::session::server::{ServerEvent, UnlinkReason};
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign};
use dstar_gateway_server::{
    AllowAllAuthorizer, FrameRate, Reflector, ReflectorConfig, ReflectorConfigBuilder,
    ReflectorError, ReflectorEvent, ShutdownHandle,
};
use station::{STREAM, Station};
use tokio::net::UdpSocket;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use checked_newtype as _;
use thiserror as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

#[expect(dead_code, reason = "the tests of an endpoint use the other packets")]
#[path = "common/station.rs"]
mod station;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
/// How long something that has to happen may take on a slow computer.
const PATIENCE: Duration = Duration::from_secs(10);
const HOUR: Duration = Duration::from_secs(3600);

/// Station with a socket that is connected to an endpoint.
struct Client {
    station: Station,
    socket: UdpSocket,
}

impl Client {
    /// Links a station to module C of the reflector at `endpoint`.
    async fn link(
        station: Station,
        endpoint: SocketAddr,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let socket = UdpSocket::bind(LOOPBACK).await?;
        socket.connect(endpoint).await?;
        let client = Self { station, socket };
        client.request_link().await?;
        Ok(client)
    }

    /// Asks for the link, also again, and waits for the answers.
    async fn request_link(&self) -> TestResult {
        for packet in self.station.link(Module::C) {
            let _length = self.socket.send(&packet).await?;
            let answer = self.receive(PATIENCE).await?;
            assert!(answer.is_some(), "no answer to {:?}", self.station);
        }
        Ok(())
    }

    /// Sends 25 frames of voice.
    async fn talk(&self) -> Result<(), std::io::Error> {
        for packet in self.station.transmission(25) {
            let _length = self.socket.send(&packet).await?;
        }
        Ok(())
    }

    /// Next datagram, or `None` if there is none within `timeout`.
    async fn receive(&self, timeout: Duration) -> Result<Option<Vec<u8>>, std::io::Error> {
        let mut buffer = [0; 128];
        match tokio::time::timeout(timeout, self.socket.recv(&mut buffer)).await {
            Ok(length) => Ok(buffer.get(..length?).map(<[u8]>::to_vec)),
            Err(_) => Ok(None),
        }
    }
}

/// Settings for a reflector with module C that does nothing by itself for an
/// hour. The voice budget plays no part.
fn settings() -> Result<
    ReflectorConfigBuilder<RoutingCallsign, BTreeSet<Module>, SocketAddr>,
    Box<dyn std::error::Error>,
> {
    Ok(ReflectorConfig::builder()
        .callsign("REF030".parse()?)
        .modules([Module::C])
        .bind(LOOPBACK)
        .keepalive_interval(HOUR)
        .keepalive_inactivity_timeout(HOUR)
        .voice_inactivity_timeout(HOUR)
        .tx_rate_limit_frames_per_sec(FrameRate::new(1000.0)?))
}

/// Reflector, and the address of each of its endpoints.
async fn new_reflector(
    config: ReflectorConfig,
) -> Result<(Reflector, Vec<(ProtocolKind, SocketAddr)>), std::io::Error> {
    let mut reflector = Reflector::new(config, AllowAllAuthorizer);
    let mut endpoints = Vec::new();
    for protocol in ProtocolKind::ALL {
        let socket = UdpSocket::bind(LOOPBACK).await?;
        endpoints.push((protocol, socket.local_addr()?));
        reflector = reflector.with_socket(protocol, socket);
    }
    Ok((reflector, endpoints))
}

/// Reflector that runs until [`Self::stop`].
struct Running {
    endpoints: Vec<(ProtocolKind, SocketAddr)>,
    shutdown: ShutdownHandle,
    run: JoinHandle<Result<(), ReflectorError>>,
}

impl Running {
    async fn start(forwarding: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let config = settings()?.cross_protocol_forwarding(forwarding).build()?;
        let (reflector, endpoints) = new_reflector(config).await?;
        Ok(Self {
            endpoints,
            shutdown: reflector.shutdown_handle(),
            run: tokio::spawn(reflector.run()),
        })
    }

    /// Stops the reflector, which must have run without an error until now.
    async fn stop(self) -> TestResult {
        self.shutdown.shutdown();
        tokio::time::timeout(PATIENCE, self.run).await???;
        Ok(())
    }
}

/// Lets two stations of every protocol talk in turn, and checks who hears them.
async fn check_who_hears(forwarding: bool) -> TestResult {
    let reflector = Running::start(forwarding).await?;
    let mut clients = Vec::new();
    for &(protocol, endpoint) in &reflector.endpoints {
        for callsign in [*b"W1AW   ", *b"N0CALL "] {
            clients.push(Client::link(Station::new(protocol, callsign), endpoint).await?);
        }
    }
    for talker in &clients {
        talker.talk().await?;
        for listener in &clients {
            let (from, to) = (talker.station, listener.station);
            if from != to && (forwarding || from.protocol == to.protocol) {
                // The packets that a station of the same protocol would send.
                let translated = Station {
                    protocol: to.protocol,
                    ..from
                };
                for (index, packet) in translated.forwarded(25).into_iter().enumerate() {
                    let received = listener.receive(PATIENCE).await?;
                    assert_eq!(received, Some(packet), "{from:?} to {to:?}: {index}");
                }
            }
            let more = listener.receive(Duration::from_millis(20)).await?;
            assert_eq!(more, None, "{from:?} to {to:?}");
        }
    }
    reflector.stop().await
}

#[tokio::test]
async fn stations_of_all_protocols_hear_each_other() -> TestResult {
    check_who_hears(true).await
}

#[tokio::test]
async fn protocols_are_separate_unless_forwarding_is_on() -> TestResult {
    check_who_hears(false).await
}

/// On Windows, the socket of the reflector gets an error for each datagram that
/// it sends to a station that is gone.
#[tokio::test]
async fn a_station_that_is_gone_does_not_stop_the_reflector() -> TestResult {
    let reflector = Running::start(true).await?;
    for &(protocol, endpoint) in &reflector.endpoints {
        let talker = Client::link(Station::new(protocol, *b"W1AW   "), endpoint).await?;
        let gone = Client::link(Station::new(protocol, *b"N0CALL "), endpoint).await?;
        drop(gone);
        talker.talk().await?;
        let _next = Client::link(Station::new(protocol, *b"KB1XYZ "), endpoint).await?;
    }
    reflector.stop().await
}

#[tokio::test]
async fn a_program_learns_who_links_and_who_talks() -> TestResult {
    let config = settings()?.cross_protocol_forwarding(true).build()?;
    let (reflector, endpoints) = new_reflector(config).await?;
    let mut events = reflector.events();
    let shutdown = reflector.shutdown_handle();
    let run = tokio::spawn(reflector.run());

    let (module, stream_id) = (Module::C, STREAM);
    let mut expected = Vec::new();
    for (protocol, endpoint) in endpoints {
        let client = Client::link(Station::new(protocol, *b"W1AW   "), endpoint).await?;
        let station = client.station;
        for packet in station
            .transmission(2)
            .into_iter()
            .chain([station.unlink()])
        {
            let _length = client.socket.send(&packet).await?;
        }
        let answer = client.receive(PATIENCE).await?;
        assert!(answer.is_some(), "{protocol}: the unlink is not answered");

        let peer = client.socket.local_addr()?;
        let callsign = station.callsign.into();
        let frame = |seq| ServerEvent::ClientStreamFrame {
            peer,
            module,
            stream_id,
            seq,
            frame: Station::voice(seq),
        };
        let reports = [
            ServerEvent::ClientLinked {
                peer,
                callsign,
                module,
            },
            ServerEvent::ClientStreamStarted {
                peer,
                module,
                stream_id,
                header: station.header(),
            },
            frame(0),
            frame(1),
            ServerEvent::ClientStreamEnded {
                peer,
                module,
                stream_id,
                reason: VoiceEndReason::Eot,
            },
            ServerEvent::ClientUnlinked {
                peer,
                callsign,
                module,
                reason: UnlinkReason::Requested,
            },
        ];
        expected.extend(reports.map(|event| ReflectorEvent { protocol, event }));
    }
    shutdown.shutdown();
    tokio::time::timeout(PATIENCE, run).await???;

    let mut received = Vec::new();
    let end = loop {
        match tokio::time::timeout(PATIENCE, events.recv()).await? {
            Ok(event) => received.push(event),
            Err(error) => break error,
        }
    };
    assert_eq!(received, expected, "everything that happened, in order");
    assert_eq!(end, RecvError::Closed, "the reflector has stopped");
    Ok(())
}

#[tokio::test]
async fn a_program_learns_that_a_transmission_stopped_without_an_end() -> TestResult {
    let config = settings()?
        .voice_inactivity_timeout(Duration::from_millis(100))
        .build()?;
    let (reflector, endpoints) = new_reflector(config).await?;
    let mut events = reflector.events();
    let run = tokio::spawn(reflector.run());
    for (protocol, endpoint) in endpoints {
        let client = Client::link(Station::new(protocol, *b"W1AW   "), endpoint).await?;
        let start = client.station.start(STREAM);
        let _length = client.socket.send(&start).await?;
        let stopped = ReflectorEvent {
            protocol,
            event: ServerEvent::ClientStreamEnded {
                peer: client.socket.local_addr()?,
                module: Module::C,
                stream_id: STREAM,
                reason: VoiceEndReason::Inactivity,
            },
        };
        while tokio::time::timeout(PATIENCE, events.recv()).await?? != stopped {}
    }
    run.abort();
    Ok(())
}

/// Puts tokio's clock forward.
async fn skip(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

#[tokio::test]
async fn a_silent_station_is_removed_by_the_clock_of_tokio() -> TestResult {
    let (reflector, endpoints) = new_reflector(settings()?.build()?).await?;
    let mut events = reflector.events();
    let run = tokio::spawn(reflector.run());
    let (mut silent, mut heard) = (Vec::new(), Vec::new());
    for (protocol, endpoint) in endpoints {
        silent.push(Client::link(Station::new(protocol, *b"W1AW   "), endpoint).await?);
        heard.push(Client::link(Station::new(protocol, *b"N0CALL "), endpoint).await?);
    }

    skip(HOUR / 2).await;
    for client in &heard {
        client.request_link().await?;
    }
    skip(HOUR / 2).await;
    let mut removed = BTreeSet::new();
    while removed.len() < silent.len() {
        let report = tokio::time::timeout(PATIENCE, events.recv()).await??;
        if let ServerEvent::ClientUnlinked { peer, reason, .. } = report.event {
            assert_eq!(reason, UnlinkReason::Silent, "{peer}");
            let _is_new = removed.insert(peer);
        }
    }
    for client in &silent {
        let peer = client.socket.local_addr()?;
        assert!(
            removed.contains(&peer),
            "silent for an hour: {:?}",
            client.station
        );
    }
    run.abort();
    Ok(())
}

#[tokio::test]
async fn the_voice_budget_grows_by_the_clock_of_tokio() -> TestResult {
    let config = settings()?
        .cross_protocol_forwarding(true)
        .tx_rate_limit_frames_per_sec(FrameRate::new(0.1)?)
        .build()?;
    let (reflector, endpoints) = new_reflector(config).await?;
    let run = tokio::spawn(reflector.run());
    let mut clients = Vec::new();
    for (protocol, endpoint) in endpoints {
        for callsign in [*b"W1AW   ", *b"N0CALL "] {
            clients.push(Client::link(Station::new(protocol, callsign), endpoint).await?);
        }
    }
    let (talker, listeners) = clients.split_first().ok_or("no station")?;
    let from = talker.station;
    // The talker as a station that speaks the protocol of the listener.
    let translated = |to: &Client| Station {
        protocol: to.station.protocol,
        ..from
    };

    for packet in [from.start(STREAM), from.frame(STREAM, 0)] {
        let _length = talker.socket.send(&packet).await?;
    }
    // Each listener gets one packet, and the next one after ten seconds.
    for listener in listeners {
        let first = listener.receive(PATIENCE).await?;
        assert_eq!(first, Some(translated(listener).start(STREAM)), "first");
        let more = listener.receive(Duration::from_millis(20)).await?;
        assert_eq!(more, None, "{:?}", listener.station);
    }
    skip(Duration::from_secs(10)).await;
    let _length = talker.socket.send(&from.frame(STREAM, 1)).await?;
    for listener in listeners {
        let next = listener.receive(PATIENCE).await?;
        assert_eq!(next, Some(translated(listener).frame(STREAM, 1)), "next");
    }
    run.abort();
    Ok(())
}
