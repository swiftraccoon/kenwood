//! `drive_connecting` links to a fake reflector, and gives up in time when
//! nobody answers.

// Dependencies that this test does not use.
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;

use aprs as _;
use pcap_parser as _;
use thiserror as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

use std::time::{Duration, Instant};

use common::fake_reflector::FakeReflector;
use common::{broken_socket, refused_socket};
use dstar_gateway::tokio_shell::{ConnectError, drive_connecting};
use dstar_gateway_core::session::Driver as _;
use dstar_gateway_core::session::client::{Configured, DExtra, Session};
use dstar_gateway_core::types::{Module, ProtocolKind};
use tokio::net::UdpSocket;

mod common;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn configured_dextra(
    peer: std::net::SocketAddr,
) -> Result<Session<DExtra, Configured>, dstar_gateway_core::TypeError> {
    Ok(Session::<DExtra, Configured>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(peer)
        .build())
}

#[tokio::test]
async fn drive_connecting_reaches_connected_against_the_fake_reflector() -> TestResult {
    let fake = FakeReflector::spawn(ProtocolKind::DExtra).await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connecting = configured_dextra(fake.address()?)?
        .connect(Instant::now())
        .map_err(|failed| failed.error)?;

    let connected = drive_connecting(connecting, &socket, Duration::from_secs(2)).await?;
    drop(connected);
    Ok(())
}

#[tokio::test]
async fn drive_connecting_times_out_against_silence() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connecting = configured_dextra(silent.local_addr()?)?
        .connect(Instant::now())
        .map_err(|failed| failed.error)?;

    let result = drive_connecting(connecting, &socket, Duration::from_millis(300)).await;
    assert!(
        matches!(result, Err(ConnectError::TimedOut(_))),
        "silence must time out: {result:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn sub_tick_deadline_expires_at_the_exact_total_budget() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connecting = configured_dextra(silent.local_addr()?)?.connect(Instant::now())?;
    let budget = Duration::from_millis(7);
    let start = tokio::time::Instant::now();
    let result = drive_connecting(connecting, &socket, budget).await;
    assert!(
        matches!(result, Err(ConnectError::TimedOut(got)) if got == budget),
        "{result:?}"
    );
    assert_eq!(
        start.elapsed(),
        budget,
        "the wait took longer than the limit"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_reflector_that_is_silent_for_too_long_has_not_refused() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let start = tokio::time::Instant::now();
    let connecting = configured_dextra(silent.local_addr()?)?.connect(start.into_std())?;
    let silence = ProtocolKind::DExtra.inactivity_timeout();
    let result = drive_connecting(connecting, &socket, 2 * silence).await;
    assert!(
        matches!(result, Err(ConnectError::TimedOut(waited)) if waited == silence),
        "{result:?}"
    );
    assert_eq!(start.elapsed(), silence, "the session gives up first");
    Ok(())
}

#[tokio::test]
async fn unrepresentable_deadline_fails_before_udp_send() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connecting = configured_dextra(silent.local_addr()?)?.connect(Instant::now())?;
    let result = drive_connecting(connecting, &socket, Duration::MAX).await;
    assert!(
        matches!(result, Err(ConnectError::DeadlineOverflow(_))),
        "{result:?}"
    );
    let mut bytes = [0_u8; 32];
    assert!(
        matches!(silent.try_recv_from(&mut bytes), Err(error)
        if error.kind() == std::io::ErrorKind::WouldBlock),
        "invalid deadline sent a datagram"
    );
    Ok(())
}

#[tokio::test]
async fn a_reflector_that_opens_its_port_late_still_links() -> TestResult {
    let (socket, closed) = refused_socket().await?;
    let mut connecting = configured_dextra(closed)?.connect(Instant::now())?;
    let _request = connecting.poll_transmit().ok_or("no request")?;
    let reflector = async {
        let reflector = UdpSocket::bind(closed).await?;
        let station = socket.local_addr()?;
        reflector.send_to(b"W1AW    BCACK\0", station).await
    };
    let (connected, sent) = tokio::join!(
        drive_connecting(connecting, &socket, Duration::from_secs(5)),
        reflector,
    );
    let _sent = sent?;
    drop(connected?);
    Ok(())
}

#[tokio::test]
async fn a_socket_that_fails_ends_the_handshake_at_once() -> TestResult {
    let mut connecting = configured_dextra("127.0.0.1:30001".parse()?)?.connect(Instant::now())?;
    let _request = connecting.poll_transmit().ok_or("no request")?;
    let socket = broken_socket()?;
    let result = drive_connecting(connecting, &socket, Duration::from_millis(500)).await;
    assert!(matches!(result, Err(ConnectError::Io(_))), "{result:?}");
    Ok(())
}

#[tokio::test]
async fn acknowledgement_from_a_foreign_socket_cannot_finish_the_handshake() -> TestResult {
    let silent = UdpSocket::bind("127.0.0.1:0").await?;
    let foreign = UdpSocket::bind("127.0.0.1:0").await?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connecting = configured_dextra(silent.local_addr()?)?.connect(Instant::now())?;
    let destination = socket.local_addr()?;
    let sender = async {
        let mut bytes = [0_u8; 32];
        let _request = silent.recv_from(&mut bytes).await?;
        let _sent = foreign.send_to(b"W1AW    BCACK\0", destination).await?;
        Ok::<_, std::io::Error>(())
    };
    // `sender` waits for a request, which is sent only within this time.
    let (result, sent) = tokio::join!(
        drive_connecting(connecting, &socket, Duration::from_millis(500)),
        sender,
    );
    sent?;
    assert!(
        matches!(result, Err(ConnectError::TimedOut(_))),
        "{result:?}"
    );
    Ok(())
}
