// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The reflectors that the connect sheet offers: POLARIS on this computer, and
//! those that the `DPlus` login server lists.

use std::net::Ipv4Addr;

use dstar_gateway::auth::{AuthClient, AuthError};
use dstar_gateway_core::hosts::{HostDirectory, HostEndpoint, HostEntry, HostName, HostSource};
use dstar_gateway_core::types::{ProtocolKind, RoutingCallsign};

/// The reflector `polaris` of `dstar-gateway-server` on this computer.
pub(crate) fn polaris() -> HostEntry {
    let Ok(name) = HostName::new("POLARIS") else {
        unreachable!("letters make a valid host name");
    };
    let protocol = ProtocolKind::DExtra;
    HostEntry {
        name,
        protocol,
        endpoint: HostEndpoint {
            address: std::net::IpAddr::V4(Ipv4Addr::LOCALHOST).into(),
            port: protocol.default_port(),
        },
        source: HostSource::Local,
    }
}

/// The answer of the `DPlus` login server.
pub(crate) type DirectoryUpdate = Result<HostDirectory, AuthError>;

/// Logs in at the `DPlus` login server and returns the reflectors it lists.
///
/// # Errors
///
/// The server does not answer, or its answer cannot be read.
pub(crate) async fn fetch_auth_directory(callsign: RoutingCallsign) -> DirectoryUpdate {
    AuthClient::new().authenticate(callsign.into()).await
}

/// The reflectors, and the line below them that tells where they come from.
pub(crate) struct ReflectorDirectory {
    hosts: HostDirectory,
    status: String,
}

impl ReflectorDirectory {
    /// The directory before the login server has answered.
    pub(crate) fn bundled() -> Self {
        Self {
            hosts: std::iter::once(polaris()).collect(),
            status: "↻ loads the REF reflectors from the DPlus login server".to_owned(),
        }
    }

    /// Takes a new answer of the login server in place of the last one. A
    /// reflector that is missing in the new answer disappears.
    pub(crate) fn replace_auth_hosts(&mut self, hosts: HostDirectory) {
        self.hosts = hosts;
        self.hosts.insert(polaris());
        self.status = format!(
            "{} reflectors: POLARIS on this computer, and those of the DPlus login server",
            self.hosts.len()
        );
    }

    /// Entries whose name contains `query`, in upper or lower case. An empty
    /// query finds all of them.
    pub(crate) fn search(&self, query: &str) -> impl Iterator<Item = &HostEntry> {
        let query = query.trim().to_ascii_uppercase();
        self.hosts
            .iter()
            .filter(move |entry| entry.name.as_str().contains(&query))
    }

    /// The line below the reflectors.
    pub(crate) fn status(&self) -> &str {
        &self.status
    }

    /// Shows another line, while a request runs or after it failed.
    pub(crate) fn set_status(&mut self, status: String) {
        self.status = status;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// An answer of the login server with these names and addresses.
    fn answer(rows: &[(&str, &str)]) -> Result<HostDirectory, Box<dyn std::error::Error>> {
        rows.iter()
            .map(|(name, address)| {
                Ok(HostEntry {
                    name: name.parse()?,
                    protocol: ProtocolKind::DPlus,
                    endpoint: HostEndpoint::from_parts(address, "20001")?,
                    source: HostSource::DPlusAuth,
                })
            })
            .collect()
    }

    fn found(directory: &ReflectorDirectory, query: &str) -> Vec<String> {
        directory
            .search(query)
            .map(|entry| format!("{} {}", entry.name, entry.endpoint))
            .collect()
    }

    #[test]
    fn a_new_answer_replaces_the_last_one_and_keeps_polaris() -> TestResult {
        let mut directory = ReflectorDirectory::bundled();
        let polaris = "POLARIS 127.0.0.1:30001";
        assert_eq!(found(&directory, ""), [polaris], "before a login");

        directory.replace_auth_hosts(answer(&[
            ("REF030", "192.0.2.30"),
            ("REF888", "192.0.2.88"),
        ])?);
        directory.replace_auth_hosts(answer(&[("REF030", "192.0.2.31")])?);
        assert_eq!(
            found(&directory, ""),
            [polaris, "REF030 192.0.2.31:20001"],
            "REF888 is gone and REF030 has its new address"
        );
        Ok(())
    }

    #[test]
    fn a_search_finds_a_part_of_the_name_in_either_case() -> TestResult {
        let mut directory = ReflectorDirectory::bundled();
        directory.replace_auth_hosts(answer(&[
            ("REF030", "192.0.2.30"),
            ("XLX030", "192.0.2.31"),
            ("REF001", "192.0.2.1"),
        ])?);
        for (query, names) in [
            (
                "030",
                vec!["REF030 192.0.2.30:20001", "XLX030 192.0.2.31:20001"],
            ),
            (" ref030 ", vec!["REF030 192.0.2.30:20001"]),
            ("DCS", vec![]),
        ] {
            assert_eq!(found(&directory, query), names, "{query:?}");
        }
        Ok(())
    }
}
