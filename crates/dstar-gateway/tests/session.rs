//! An [`AsyncSession`](dstar_gateway::tokio_shell::AsyncSession) works the same
//! way for every protocol, against fake reflectors.

// Dependencies that this test does not use.
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;

use aprs as _;
use pcap_parser as _;
use thiserror as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::fake_reflector::FakeReflector;
use common::{broken_socket, failing_login, refused_socket, target};
use dstar_gateway::tokio_shell::{AsyncSession, Connector, ShellError};
use dstar_gateway_core::codec::{Packet, StreamEncoder};
use dstar_gateway_core::session::Driver as _;
use dstar_gateway_core::session::client::{
    Connected, DExtra, DisconnectReason, Event, Session, VoiceEndReason,
};
use dstar_gateway_core::session::server::{ServerEvent, ServerSessionCore, UnlinkReason};
use dstar_gateway_core::types::{Callsign, FrameSequence, Module, ProtocolKind, StreamId, Suffix};
use dstar_gateway_core::{DstarHeader, HeaderFlags, NullSink, VoiceFrame};
use tokio::net::UdpSocket;
use tokio::time::timeout;

mod common;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// How long something that has to happen may take on a slow computer.
const PATIENCE: Duration = Duration::from_secs(10);
const STREAM: StreamId = StreamId::new(0x1234).unwrap();
const VOICE: VoiceFrame = VoiceFrame {
    ambe: [0x11; 9],
    slow_data: [0x22; 3],
};
/// Header without spare flags, which every protocol carries unchanged.
const HEADER: DstarHeader = DstarHeader {
    flags: HeaderFlags::NONE,
    rpt2: Callsign::from_wire_bytes(*b"REF030 C"),
    rpt1: Callsign::from_wire_bytes(*b"W1AW   B"),
    ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
    my_call: Callsign::from_wire_bytes(*b"W1AW    "),
    my_suffix: Suffix::from_wire_bytes(*b"TEST"),
};

/// Link to a new fake reflector of `protocol`.
async fn link(
    protocol: ProtocolKind,
) -> Result<(FakeReflector, AsyncSession), Box<dyn std::error::Error>> {
    let reflector = FakeReflector::spawn(protocol).await?;
    let target = target(protocol, reflector.address()?)?;
    let link = Connector::new()
        .with_auth_client(failing_login())
        .connect(&target)
        .await?;
    Ok((reflector, link.session))
}

/// Next event of the session.
async fn next(session: &mut AsyncSession) -> Result<Event, Box<dyn std::error::Error>> {
    timeout(PATIENCE, session.next_event())
        .await?
        .ok_or_else(|| "the session ended".into())
}

#[tokio::test]
async fn a_reflector_understands_link_stream_and_unlink() -> TestResult {
    let station = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 40_000);
    for protocol in ProtocolKind::ALL {
        let (reflector, mut session) = link(protocol).await?;
        session.send_header(HEADER, STREAM).await?;
        let mut sequence = FrameSequence::ZERO;
        for _ in 0..5 {
            session.send_voice(STREAM, sequence, VOICE).await?;
            sequence = sequence.next();
        }
        session.send_eot(STREAM, sequence).await?;
        session.disconnect().await?;
        assert_eq!(
            session.disconnect_reason(),
            Some(DisconnectReason::UnlinkAcked),
            "{protocol}: the reflector confirmed the end"
        );

        let mut server = ServerSessionCore::new(protocol, station, Module::C);
        for datagram in reflector.received() {
            let packet = Packet::decode(protocol, &datagram, &mut NullSink)?;
            server.handle_packet(Instant::now(), packet);
        }
        let events: Vec<ServerEvent> = std::iter::from_fn(|| server.pop_event()).collect();

        let mut expected = vec![
            ServerEvent::ClientLinked {
                peer: station,
                callsign: HEADER.my_call,
                module: Module::C,
            },
            ServerEvent::ClientStreamStarted {
                peer: station,
                module: Module::C,
                stream_id: STREAM,
                header: HEADER,
            },
        ];
        expected.extend((0..5).map(|seq| ServerEvent::ClientStreamFrame {
            peer: station,
            module: Module::C,
            stream_id: STREAM,
            seq,
            frame: VOICE,
        }));
        expected.push(ServerEvent::ClientStreamEnded {
            peer: station,
            module: Module::C,
            stream_id: STREAM,
            reason: VoiceEndReason::Eot,
        });
        expected.push(ServerEvent::ClientUnlinked {
            peer: station,
            callsign: HEADER.my_call,
            module: Module::C,
            reason: UnlinkReason::Requested,
        });
        assert_eq!(events, expected, "{protocol}");
    }
    Ok(())
}

#[tokio::test]
async fn a_link_that_the_reflector_ends_is_over_at_once() -> TestResult {
    let reason = DisconnectReason::EndedByReflector;
    for protocol in ProtocolKind::ALL {
        let (reflector, mut session) = link(protocol).await?;
        // `xlxd` ends the link of a station that it has not heard for too long.
        reflector
            .send(match protocol {
                ProtocolKind::DPlus => b"\x05\0\x18\0\0",
                ProtocolKind::DExtra => b"          \0",
                ProtocolKind::Dcs => b"W1AW    B\0DCS030  \0",
            })
            .await?;
        let peer = reflector.address()?;
        for event in [Event::Connected { peer }, Event::Disconnected { reason }] {
            assert_eq!(next(&mut session).await?, event, "{protocol}");
        }
        let last = timeout(PATIENCE, session.next_event()).await?;
        assert_eq!(last, None, "{protocol}: the session is over");

        let result = session.disconnect().await;
        assert!(
            matches!(
                result,
                Err(ShellError::DisconnectedBeforeUnlink {
                    reason: DisconnectReason::EndedByReflector
                })
            ),
            "{protocol}: nobody asked for the end: {result:?}"
        );
    }
    Ok(())
}

/// Session that the `DExtra` reflector at `peer` has just accepted.
fn accepted(peer: SocketAddr) -> Result<Session<DExtra, Connected>, Box<dyn std::error::Error>> {
    let now = Instant::now();
    let mut session = Session::<DExtra, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(peer)
        .build()
        .connect(now)?;
    let _request = session.poll_transmit().ok_or("no request")?;
    session.handle_input(now, peer, b"W1AW    BCACK\0")?;
    Ok(session.promote()?)
}

#[tokio::test]
async fn a_reflector_that_closes_its_port_for_a_while_keeps_its_link() -> TestResult {
    let (socket, closed) = refused_socket().await?;
    let station = socket.local_addr()?;
    let mut session = AsyncSession::spawn(accepted(closed)?, Arc::new(socket));
    assert_eq!(
        next(&mut session).await?,
        Event::Connected { peer: closed },
        "the task runs"
    );
    let reflector = UdpSocket::bind(closed).await?;
    let _sent = reflector.send_to(b"          \0", station).await?;
    timeout(PATIENCE, session.join()).await??;
    assert_eq!(
        session.disconnect_reason(),
        Some(DisconnectReason::EndedByReflector),
        "the session heard the reflector again"
    );
    Ok(())
}

#[tokio::test]
async fn a_socket_that_fails_ends_the_session_with_its_error() -> TestResult {
    let session = accepted("127.0.0.1:30001".parse()?)?;
    let mut session = AsyncSession::spawn(session, Arc::new(broken_socket()?));
    let result = timeout(PATIENCE, session.join()).await?;
    assert!(matches!(result, Err(ShellError::Receive(_))), "{result:?}");
    Ok(())
}

/// Packets of a reflector for a stream with one frame.
fn stream_packets(protocol: ProtocolKind) -> Vec<Vec<u8>> {
    let stream = StreamEncoder {
        protocol,
        stream_id: STREAM,
        header: HEADER,
    };
    let first = FrameSequence::ZERO;
    let mut packets = stream.encode_start();
    packets.push(stream.encode_frame(first, &VOICE));
    packets.push(stream.encode_end(first.next()));
    packets
}

#[tokio::test]
async fn a_received_stream_gives_the_same_events_for_every_protocol() -> TestResult {
    for protocol in ProtocolKind::ALL {
        let (reflector, mut session) = link(protocol).await?;
        for packet in stream_packets(protocol) {
            reflector.send(&packet).await?;
        }
        let expected = [
            Event::Connected {
                peer: reflector.address()?,
            },
            Event::VoiceStart {
                stream_id: STREAM,
                header: HEADER,
                diagnostics: Vec::new(),
            },
            Event::VoiceFrame {
                stream_id: STREAM,
                seq: 0,
                frame: VOICE,
            },
            Event::VoiceEnd {
                stream_id: STREAM,
                reason: VoiceEndReason::Eot,
            },
        ];
        for event in expected {
            assert_eq!(next(&mut session).await?, event, "{protocol}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn only_the_reflector_counts_as_activity() -> TestResult {
    let (reflector, session) = link(ProtocolKind::DExtra).await?;
    let mut activity = session.activity();
    let before = *activity.borrow_and_update();

    let stranger = UdpSocket::bind("127.0.0.1:0").await?;
    let station = reflector.station().ok_or("no station")?;
    let _length = stranger.send_to(b"XRF030  \0", station).await?;
    assert!(
        timeout(Duration::from_millis(250), activity.changed())
            .await
            .is_err(),
        "a datagram of a stranger is no activity"
    );

    reflector.send(b"XRF030  \0").await?;
    timeout(PATIENCE, activity.changed()).await??;
    assert!(*activity.borrow() > before, "a poll of the reflector is");
    Ok(())
}
