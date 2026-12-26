//! Fake reflector and link targets for the tests on loopback sockets.

#![expect(dead_code, reason = "each test uses a part of it")]

use std::net::SocketAddr;
use std::time::Duration;

use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{Module, ProtocolKind};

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

/// Login client that gives up before it opens a connection.
pub(crate) const fn failing_login() -> AuthClient {
    AuthClient::new().with_connect_timeout(Duration::ZERO)
}
