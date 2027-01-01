//! Packets that an endpoint writes itself: refusals and keepalives.
//!
//! The session of a client writes all other answers.

use dstar_gateway_core::codec::{Link2Result, Packet, Poll, dcs, dplus, encode_link_nak};
use dstar_gateway_core::types::{ProtocolKind, RepeaterIdentity, RoutingCallsign};

use crate::client_pool::ClientSnapshot;

/// Packet that refuses a request, or `None` if it does not ask for a link.
pub(crate) fn refusal(request: &Packet) -> Option<Vec<u8>> {
    match *request {
        Packet::Link1 | Packet::Link2 { .. } => {
            Some(dplus::encode_link2_reply(Link2Result::Busy).to_vec())
        }
        Packet::Link {
            station,
            reflector_module,
            ..
        } => Some(encode_link_nak(station, Some(reflector_module)).to_vec()),
        _ => None,
    }
}

/// Packet that keeps the link of a client alive, in the form that `xlxd` sends
/// (`EncodeKeepAlivePacket` in `xlxd/src/cdplusprotocol.cpp`,
/// `xlxd/src/cdextraprotocol.cpp` and `xlxd/src/cdcsprotocol.cpp`).
///
/// Returns `None` for a client that is not linked yet.
pub(crate) fn keepalive(
    protocol: ProtocolKind,
    reflector: RoutingCallsign,
    client: &ClientSnapshot,
) -> Option<Vec<u8>> {
    let module = client.module?;
    let packet = match protocol {
        ProtocolKind::DPlus => Poll::DPlus.encode(),
        ProtocolKind::DExtra => Poll::DExtra {
            callsign: reflector.into(),
        }
        .encode(),
        ProtocolKind::Dcs => {
            let station = RepeaterIdentity {
                callsign: client.client_callsign?.try_into().ok()?,
                module: client.client_module?,
            };
            let reflector = RepeaterIdentity {
                callsign: reflector,
                module,
            };
            dcs::encode_keepalive(reflector, station).to_vec()
        }
    };
    Some(packet)
}
