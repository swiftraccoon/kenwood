//! Fake reflector and link targets for the tests on loopback sockets.

#![expect(dead_code, reason = "each test uses a part of it")]

use std::net::SocketAddr;
use std::time::Duration;

use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{Module, ProtocolKind};
use tokio::net::UdpSocket;

pub(crate) mod fake_reflector;

/// Module C of the reflector at `peer`, for station W1AW on module B.
pub(crate) fn target(
    protocol: ProtocolKind,
    peer: SocketAddr,
) -> Result<LinkTarget, Box<dyn std::error::Error>> {
    Ok(LinkTarget {
        protocol: match protocol {
            ProtocolKind::DPlus => ClientProtocol::DPlus,
            ProtocolKind::DExtra => ClientProtocol::DExtra,
            ProtocolKind::Dcs => ClientProtocol::Dcs("DCS030".parse()?),
        },
        endpoint: peer.to_string().parse::<HostEndpoint>()?,
        callsign: "W1AW".parse()?,
        local_module: Module::B,
        reflector_module: Module::C,
    })
}

/// A socket that has just learned that the port at the address is closed.
pub(crate) async fn refused_socket() -> std::io::Result<(UdpSocket, SocketAddr)> {
    let closed = UdpSocket::bind("127.0.0.1:0").await?.local_addr()?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    // macOS tells only a connected socket.
    socket.connect(closed).await?;
    let _sent = socket.send(b"W1AW").await?;
    let _told = tokio::time::timeout(Duration::from_millis(100), socket.readable()).await;
    Ok((socket, closed))
}

/// A socket that fails, because its runtime has ended.
pub(crate) fn broken_socket() -> std::io::Result<UdpSocket> {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let entered = runtime.enter();
    let socket = UdpSocket::from_std(socket)?;
    drop(entered);
    runtime.shutdown_background();
    Ok(socket)
}

/// Login client that gives up before it opens a connection.
pub(crate) const fn failing_login() -> AuthClient {
    AuthClient::new().with_connect_timeout(Duration::ZERO)
}
