//! A running reflector and its clients on loopback sockets.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use dstar_gateway_core::types::{Module, ProtocolKind};
use dstar_gateway_server::{AllowAllAuthorizer, FrameRate, Reflector, ReflectorConfig};
use station::Station;
use tokio::net::UdpSocket;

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

    /// Next datagram, or `None` if there is none within `timeout`.
    async fn receive(&self, timeout: Duration) -> Result<Option<Vec<u8>>, std::io::Error> {
        let mut buffer = [0; 128];
        match tokio::time::timeout(timeout, self.socket.recv(&mut buffer)).await {
            Ok(length) => Ok(buffer.get(..length?).map(<[u8]>::to_vec)),
            Err(_) => Ok(None),
        }
    }
}

/// Let two stations of every protocol talk in turn, and check who hears them.
async fn check_who_hears(forwarding: bool) -> TestResult {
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
    let shutdown = reflector.shutdown_handle();
    let run = tokio::spawn(reflector.run());

    let mut clients = Vec::new();
    for (protocol, endpoint) in endpoints {
        for callsign in [*b"W1AW   ", *b"N0CALL "] {
            clients.push(Client::link(Station::new(protocol, callsign), endpoint).await?);
        }
    }
    for talker in &clients {
        for packet in talker.station.transmission(25) {
            let _length = talker.socket.send(&packet).await?;
        }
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

    shutdown.shutdown();
    tokio::time::timeout(Duration::from_secs(2), run).await???;
    Ok(())
}

#[tokio::test]
async fn stations_of_all_protocols_hear_each_other() -> TestResult {
    check_who_hears(true).await
}

#[tokio::test]
async fn protocols_are_separate_unless_forwarding_is_on() -> TestResult {
    check_who_hears(false).await
}
