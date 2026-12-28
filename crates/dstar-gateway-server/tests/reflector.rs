//! A running reflector and its clients on loopback sockets.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use dstar_gateway_core::types::{Module, ProtocolKind};
use dstar_gateway_server::{
    AllowAllAuthorizer, FrameRate, Reflector, ReflectorConfig, ReflectorError, ShutdownHandle,
};
use station::Station;
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

use checked_newtype as _;
use cli_console as _;
use thiserror as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

#[expect(dead_code, reason = "the tests of an endpoint use the other packets")]
#[path = "common/station.rs"]
mod station;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
/// How long a datagram that has to come may take.
const PATIENCE: Duration = Duration::from_secs(1);

/// Station with a socket that is connected to an endpoint.
struct Client {
    station: Station,
    socket: UdpSocket,
}

impl Client {
    /// Link a station to module C of the reflector at `endpoint`.
    async fn link(
        station: Station,
        endpoint: SocketAddr,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let socket = UdpSocket::bind(LOOPBACK).await?;
        socket.connect(endpoint).await?;
        let client = Self { station, socket };
        for packet in station.link(Module::C) {
            let _length = client.socket.send(&packet).await?;
            let answer = client.receive(PATIENCE).await?;
            assert!(answer.is_some(), "no answer to {station:?}");
        }
        Ok(client)
    }

    /// Send 25 frames of voice.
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

/// Reflector with module C that serves every protocol.
struct Running {
    endpoints: Vec<(ProtocolKind, SocketAddr)>,
    shutdown: ShutdownHandle,
    run: JoinHandle<Result<(), ReflectorError>>,
}

impl Running {
    async fn start(forwarding: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let config = ReflectorConfig::builder()
            .callsign("REF030".parse()?)
            .modules([Module::C])
            .bind(LOOPBACK)
            .cross_protocol_forwarding(forwarding)
            // Neither keepalives nor the voice budget play a part here.
            .keepalive_interval(Duration::from_secs(3600))
            .tx_rate_limit_frames_per_sec(FrameRate::new(1000.0)?)
            .build()?;
        let mut reflector = Reflector::new(config, AllowAllAuthorizer);
        let mut endpoints = Vec::new();
        for protocol in ProtocolKind::ALL {
            let socket = UdpSocket::bind(LOOPBACK).await?;
            endpoints.push((protocol, socket.local_addr()?));
            reflector = reflector.with_socket(protocol, socket);
        }
        Ok(Self {
            endpoints,
            shutdown: reflector.shutdown_handle(),
            run: tokio::spawn(reflector.run()),
        })
    }

    /// Stop the reflector, which must have run without an error until now.
    async fn stop(self) -> TestResult {
        self.shutdown.shutdown();
        tokio::time::timeout(Duration::from_secs(2), self.run).await???;
        Ok(())
    }
}

/// Let two stations of every protocol talk in turn, and check who hears them.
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
