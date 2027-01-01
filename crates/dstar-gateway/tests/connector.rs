//! A [`Connector`] links to fake reflectors of every protocol, with a login
//! server on this computer.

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
use common::{failing_login, target};
use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::{ConnectError, Connector, LinkFailure};
use dstar_gateway_core::types::ProtocolKind;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, UdpSocket};

mod common;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Client of a login server that lists `REF030` at 192.0.2.30 to one station.
async fn login() -> std::io::Result<AuthClient> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    drop(tokio::spawn(async move {
        let (mut station, _) = listener.accept().await?;
        let mut request = [0; 56];
        let _count = station.read_exact(&mut request).await?;
        let answer = [
            b"\x22\xC0\x01\0\0\0\0\0".as_slice(),
            b"192.0.2.30\0\0\0\0\0\0",
            b"REF030  A\x80",
        ];
        station.write_all(&answer.concat()).await
    }));
    Ok(AuthClient::new().with_endpoint(address))
}

#[tokio::test]
async fn dextra_and_dcs_link_without_a_login() -> TestResult {
    let reflector = FakeReflector::spawn(ProtocolKind::DExtra).await?;
    let peer = reflector.address()?;
    let link = Connector::new()
        .connect(&target(ProtocolKind::DExtra, peer)?)
        .await?;
    assert_eq!(link.peer, peer, "address of the DExtra reflector");
    assert!(link.login.is_none(), "DExtra has no login");
    assert_eq!(
        reflector.received(),
        [b"W1AW    BC\x0B"],
        "station, its module and the module of the reflector"
    );

    let reflector = FakeReflector::spawn(ProtocolKind::Dcs).await?;
    let link = Connector::new()
        .connect(&target(ProtocolKind::Dcs, reflector.address()?)?)
        .await?;
    assert!(link.login.is_none(), "DCS has no login");
    let packets = reflector.received();
    let request = packets.first().ok_or("no link request")?;
    assert_eq!(
        request.get(..19),
        Some(b"W1AW    BC\0DCS030  ".as_slice()),
        "the request names the reflector"
    );
    Ok(())
}

#[tokio::test]
async fn a_dplus_link_comes_with_the_list_of_the_login_server() -> TestResult {
    let reflector = FakeReflector::spawn(ProtocolKind::DPlus).await?;
    let peer = reflector.address()?;
    let link = Connector::new()
        .with_auth_client(login().await?)
        .connect(&target(ProtocolKind::DPlus, peer)?)
        .await?;

    assert_eq!(link.peer, peer, "the target counts, not the list");
    let listed = link.login.ok_or("no login")??;
    let texts: Vec<String> = listed
        .iter()
        .map(|entry| format!("{} {}", entry.name, entry.endpoint))
        .collect();
    assert_eq!(texts, ["REF030 192.0.2.30:20001"], "answer of the login");
    Ok(())
}

#[tokio::test]
async fn a_failed_login_does_not_end_the_attempt() -> TestResult {
    let reflector = FakeReflector::spawn(ProtocolKind::DPlus).await?;
    let link = Connector::new()
        .with_auth_client(failing_login())
        .connect(&target(ProtocolKind::DPlus, reflector.address()?)?)
        .await?;
    assert!(
        matches!(link.login, Some(Err(_))),
        "the link tells that the login failed: {:?}",
        link.login
    );
    Ok(())
}

#[tokio::test]
async fn a_refusal_is_no_timeout_and_names_the_failed_login() -> TestResult {
    let reflector = FakeReflector::spawn_refusing().await?;
    let error = Connector::new()
        .with_auth_client(failing_login())
        .connect(&target(ProtocolKind::DPlus, reflector.address()?)?)
        .await
        .err()
        .ok_or("a refused link came about")?;
    assert!(
        matches!(
            error.failure,
            LinkFailure::Handshake(ConnectError::Rejected)
        ),
        "{error:?}"
    );
    let login = error.login.as_ref().ok_or("the failed login is missing")?;
    let text = error.to_string();
    assert!(text.contains("refused the link"), "refusal in {text:?}");
    assert!(text.contains(&login.to_string()), "login in {text:?}");
    Ok(())
}

#[tokio::test]
async fn a_login_without_an_answer_ends_with_the_limit_for_all_steps() -> TestResult {
    let silent = TcpListener::bind("127.0.0.1:0").await?;
    let reflector = UdpSocket::bind("127.0.0.1:0").await?;
    let limit = Duration::from_millis(50);
    let started = Instant::now();
    let error = Connector::new()
        .with_auth_client(AuthClient::new().with_endpoint(silent.local_addr()?))
        .with_timeout(limit)
        .connect(&target(ProtocolKind::DPlus, reflector.local_addr()?)?)
        .await
        .err()
        .ok_or("a silent login server allowed a link")?;
    assert!(
        matches!(error.failure, LinkFailure::TimedOut(reported) if reported == limit),
        "{error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the login went on for {:?}",
        started.elapsed()
    );
    Ok(())
}

#[tokio::test]
async fn a_limit_beyond_the_clock_is_refused_before_any_packet() -> TestResult {
    let reflector = UdpSocket::bind("127.0.0.1:0").await?;
    let error = Connector::new()
        .with_timeout(Duration::MAX)
        .connect(&target(ProtocolKind::DExtra, reflector.local_addr()?)?)
        .await
        .err()
        .ok_or("an endless limit was accepted")?;
    assert!(
        matches!(
            error.failure,
            LinkFailure::Handshake(ConnectError::DeadlineOverflow(Duration::MAX))
        ),
        "{error:?}"
    );
    let mut packet = [0; 64];
    assert!(
        reflector.try_recv_from(&mut packet).is_err(),
        "nothing was sent"
    );
    Ok(())
}
