//! What a client session has to know.

use std::net::SocketAddr;

use crate::types::{DcsReflector, Module, ProtocolKind, RoutingCallsign, TypeError};

/// The protocol of a link, with the name of the reflector where its packets
/// contain it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientProtocol {
    /// [`ProtocolKind::DPlus`].
    DPlus,
    /// [`ProtocolKind::DExtra`].
    DExtra,
    /// [`ProtocolKind::Dcs`]. The packets that begin, keep and end a link name
    /// the reflector.
    Dcs(DcsReflector),
}

impl ClientProtocol {
    /// The protocol `kind` for a link to `reflector`.
    ///
    /// # Errors
    ///
    /// [`TypeError::InvalidDcsReflector`] for [`ProtocolKind::Dcs`] and a
    /// reflector whose name does not begin with `DCS`.
    ///
    /// ```
    /// use dstar_gateway_core::{ClientProtocol, ProtocolKind};
    ///
    /// let protocol = ClientProtocol::for_reflector(ProtocolKind::Dcs, "DCS001".parse()?)?;
    /// assert_eq!(protocol.kind(), ProtocolKind::Dcs);
    ///
    /// let other = "XRF001".parse()?;
    /// assert!(ClientProtocol::for_reflector(ProtocolKind::Dcs, other).is_err());
    /// # Ok::<(), dstar_gateway_core::TypeError>(())
    /// ```
    pub fn for_reflector(
        kind: ProtocolKind,
        reflector: RoutingCallsign,
    ) -> Result<Self, TypeError> {
        Ok(match kind {
            ProtocolKind::DPlus => Self::DPlus,
            ProtocolKind::DExtra => Self::DExtra,
            ProtocolKind::Dcs => Self::Dcs(reflector.try_into()?),
        })
    }

    /// The protocol without the name.
    #[must_use]
    pub const fn kind(self) -> ProtocolKind {
        match self {
            Self::DPlus => ProtocolKind::DPlus,
            Self::DExtra => ProtocolKind::DExtra,
            Self::Dcs(_) => ProtocolKind::Dcs,
        }
    }
}

/// What a [`SessionCore`](super::SessionCore) has to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionConfig {
    /// The protocol.
    pub protocol: ClientProtocol,
    /// The callsign of the station.
    pub callsign: RoutingCallsign,
    /// The module of the station.
    pub local_module: Module,
    /// The module of the reflector to link to.
    pub reflector_module: Module,
    /// The UDP address of the reflector.
    pub peer: SocketAddr,
}
