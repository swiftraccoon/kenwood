//! Links to real reflectors.
//!
//! One test sends voice, which everybody on that module of the reflector hears.
//! It does nothing unless `DSTAR_TEST_TX_OK=1` is set. The others only link and
//! listen. All need the feature and `--ignored`:
//!
//! ```bash
//! DSTAR_TEST_CALLSIGN=N0CALL \
//! cargo test -p dstar-gateway --features hardware-tests --test hardware -- --test-threads=1 --ignored
//! ```
//!
//! | Variable | Value | Default |
//! |---|---|---|
//! | `DSTAR_TEST_CALLSIGN` | your callsign | `TEST` |
//! | `DSTAR_TEST_REFLECTOR_DPLUS` | host name of a `REF` reflector | `REF030` |
//! | `DSTAR_TEST_REFLECTOR_DEXTRA` | host name of an `XRF` or `XLX` reflector | `XLX307` |
//! | `DSTAR_TEST_REFLECTOR_DCS` | host name of a `DCS` reflector | `DCS001` |
//! | `DSTAR_TEST_REFLECTOR_DCS_CALLSIGN` | its name, which the packets contain | `DCS001` |
//! | `DSTAR_TEST_REFLECTOR_CALLSIGN` | name of the `REF` reflector in the header of the voice | `REF030` |
//! | `DSTAR_TEST_TX_OK` | `1` to send voice | not set |
//!
//! The port is the default of the protocol, the module is C.

#![cfg(feature = "hardware-tests")]

// Dependencies that this test does not use.
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;

use aprs as _;
use pcap_parser as _;
use thiserror as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

use std::time::Duration;

use dstar_gateway::tokio_shell::{AsyncSession, Connector, Link, LinkTarget};
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{FrameSequence, Module, ProtocolKind, StreamId, Suffix};
use dstar_gateway_core::voice::VoiceFrame;
use tokio::time::timeout;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// How long a session receives before it ends.
const LISTEN_DURATION: Duration = Duration::from_secs(5);

/// How long a link may take to end.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(7);

/// An environment variable, or the default if it is not set.
fn variable(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

/// Module C of the reflector on the default port of the protocol.
///
/// `name` counts for DCS only.
fn target(
    protocol: ProtocolKind,
    host: &str,
    name: &str,
) -> Result<LinkTarget, Box<dyn std::error::Error>> {
    Ok(LinkTarget {
        protocol: ClientProtocol::for_reflector(protocol, name.parse()?)?,
        endpoint: HostEndpoint {
            address: host.parse()?,
            port: protocol.default_port(),
        },
        callsign: variable("DSTAR_TEST_CALLSIGN", "TEST").parse()?,
        local_module: Module::B,
        reflector_module: Module::C,
    })
}

/// Reads and drops events for this long. The contents depend on who talks.
async fn listen_for(session: &mut AsyncSession, duration: Duration) {
    let end = tokio::time::Instant::now() + duration;
    while let Ok(Some(_)) = tokio::time::timeout_at(end, session.next_event()).await {}
}

/// Links, listens and unlinks. A `DPlus` login has to succeed.
async fn link_and_listen(target: LinkTarget) -> TestResult {
    let Link {
        mut session, login, ..
    } = Connector::new().connect(&target).await?;
    if let Some(login) = login {
        let _hosts = login?;
    }
    listen_for(&mut session, LISTEN_DURATION).await;
    timeout(DISCONNECT_TIMEOUT, session.disconnect()).await??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "links to a real reflector"]
async fn a_dplus_reflector_accepts_and_ends_a_link() -> TestResult {
    let host = variable("DSTAR_TEST_REFLECTOR_DPLUS", "REF030");
    link_and_listen(target(ProtocolKind::DPlus, &host, "REF030")?).await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "links to a real reflector"]
async fn a_dextra_reflector_accepts_and_ends_a_link() -> TestResult {
    let host = variable("DSTAR_TEST_REFLECTOR_DEXTRA", "XLX307");
    link_and_listen(target(ProtocolKind::DExtra, &host, "XLX307")?).await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "links to a real reflector"]
async fn a_dcs_reflector_accepts_and_ends_a_link() -> TestResult {
    let host = variable("DSTAR_TEST_REFLECTOR_DCS", "DCS001");
    let name = variable("DSTAR_TEST_REFLECTOR_DCS_CALLSIGN", "DCS001");
    link_and_listen(target(ProtocolKind::Dcs, &host, &name)?).await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sends voice to a real reflector"]
async fn dplus_voice_burst_to_real_reflector() -> TestResult {
    // Stations around the world transmit what the reflector gets.
    if std::env::var("DSTAR_TEST_TX_OK").ok().as_deref() != Some("1") {
        eprintln!("nothing sent: set DSTAR_TEST_TX_OK=1 to send voice to a real reflector");
        return Ok(());
    }

    let host = variable("DSTAR_TEST_REFLECTOR_DPLUS", "REF030");
    let name = variable("DSTAR_TEST_REFLECTOR_CALLSIGN", "REF030");
    let target = target(ProtocolKind::DPlus, &host, &name)?;
    let mut session = Connector::new().connect(&target).await?.session;

    // Read what the reflector already sent, then send a header, three voice
    // frames and the end of the stream.
    listen_for(&mut session, Duration::from_millis(500)).await;
    let header = DstarHeader::for_relay(
        target.routing(name.parse()?),
        target.callsign.into(),
        Suffix::EMPTY,
    );
    let sid = StreamId::new(0x1234).ok_or("zero stream id")?;
    session.send_header(header, sid).await?;

    let mut sequence = FrameSequence::ZERO;
    for _ in 0..3 {
        session
            .send_voice(sid, sequence, VoiceFrame::silence())
            .await?;
        sequence = sequence.next();
    }
    session.send_eot(sid, sequence).await?;
    timeout(DISCONNECT_TIMEOUT, session.disconnect()).await??;
    Ok(())
}
