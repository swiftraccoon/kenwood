//! What the examples share: the arguments that describe a link.

use std::error::Error;

use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{Module, ProtocolKind};

// Dependencies of the tests that an example need not use.
use aprs as _;
use pcap_parser as _;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;
use thiserror as _;
use tracing as _;
use trybuild as _;

/// The link that a station, the name and address of a reflector and one of its
/// modules describe.
///
/// The first letters of the name tell the protocol: `REF` is `DPlus`, `XRF` and
/// `XLX` are `DExtra`, `DCS` is DCS.
pub(crate) fn target(
    callsign: &str,
    reflector: &str,
    endpoint: &str,
    module: &str,
) -> Result<LinkTarget, Box<dyn Error>> {
    let protocol = ProtocolKind::from_reflector_prefix(reflector)
        .ok_or("the name of a reflector begins with REF, XRF, XLX or DCS")?;
    Ok(LinkTarget {
        protocol: ClientProtocol::for_reflector(protocol, reflector.parse()?)?,
        endpoint: endpoint.parse()?,
        callsign: callsign.parse()?,
        local_module: Module::B,
        reflector_module: module.parse()?,
    })
}
