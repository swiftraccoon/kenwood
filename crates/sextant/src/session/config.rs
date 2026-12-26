// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! What the operator wants to link to.

use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::header::RelayRouting;
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::session::client::ClientProtocol;
use dstar_gateway_core::types::{ProtocolKind, RoutingCallsign, TypeError};

use super::ConnStatus;

/// A link that passed every check of the connection form.
#[derive(Debug, Clone)]
pub(crate) struct ConnectConfig {
    pub(super) target: LinkTarget,
    pub(super) reflector: RoutingCallsign,
    pub(super) reconnect_on_drop: bool,
}

impl ConnectConfig {
    /// # Errors
    ///
    /// [`TypeError::InvalidDcsReflector`] if DCS is to reach a reflector whose
    /// name does not begin with `DCS`.
    pub(crate) fn new(
        protocol: ProtocolKind,
        routing: RelayRouting,
        endpoint: HostEndpoint,
        reconnect_on_drop: bool,
    ) -> Result<Self, TypeError> {
        Ok(Self {
            target: LinkTarget {
                protocol: ClientProtocol::for_reflector(protocol, routing.reflector)?,
                endpoint,
                callsign: routing.operator,
                local_module: routing.local_module,
                reflector_module: routing.reflector_module,
            },
            reflector: routing.reflector,
            reconnect_on_drop,
        })
    }

    /// Callsign of the operator.
    pub(crate) const fn callsign(&self) -> RoutingCallsign {
        self.target.callsign
    }

    /// Routing of the headers that the operator sends over the link.
    pub(super) const fn routing(&self) -> RelayRouting {
        self.target.routing(self.reflector)
    }

    /// Status while the link comes about.
    pub(super) fn connecting(&self) -> ConnStatus {
        ConnStatus::Connecting {
            peer: self.target.endpoint.clone(),
        }
    }

    /// Status while the link is up.
    pub(super) fn connected(&self) -> ConnStatus {
        ConnStatus::Connected {
            reflector: self.reflector.to_string(),
            module: self.target.reflector_module.as_char(),
        }
    }
}

#[cfg(test)]
mod tests {
    use dstar_gateway_core::types::Module;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn config(protocol: ProtocolKind) -> Result<ConnectConfig, Box<dyn std::error::Error>> {
        Ok(ConnectConfig::new(
            protocol,
            RelayRouting {
                operator: "W1AW".parse()?,
                local_module: Module::A,
                reflector: "POLARIS".parse()?,
                reflector_module: Module::B,
            },
            "127.0.0.1:30051".parse()?,
            false,
        )?)
    }

    #[test]
    fn dcs_needs_the_name_of_a_dcs_reflector() {
        assert!(
            config(ProtocolKind::Dcs).is_err(),
            "POLARIS is no DCS reflector"
        );
    }

    #[test]
    fn headers_carry_the_names_and_modules_of_the_form() -> TestResult {
        let config = config(ProtocolKind::DExtra)?;
        let routing = config.routing();
        assert_eq!(routing.operator, config.callsign(), "operator");
        assert_eq!(routing.reflector.to_string(), "POLARIS", "reflector");
        assert_eq!(
            (routing.local_module, routing.reflector_module),
            (Module::A, Module::B),
            "modules"
        );
        Ok(())
    }
}
