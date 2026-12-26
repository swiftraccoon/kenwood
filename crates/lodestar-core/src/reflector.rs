// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The list of reflectors that the app shows.
//!
//! [`default_reflectors`] returns the entries of the bundled files
//! `data/DPlus_Hosts.txt`, `data/DExtra_Hosts.txt` and `data/DCS_Hosts.txt`.
//! [`fetch_dplus_directory`](crate::fetch_dplus_directory) asks the `DPlus`
//! login server for its own, and [`merge_directories`] makes one list of both:
//!
//! ```
//! use lodestar_core::{
//!     DirectoryEntry, DirectorySource, Reflector, ReflectorProtocol, merge_directories,
//! };
//!
//! let entry = |host: &str, source| DirectoryEntry {
//!     reflector: Reflector {
//!         name: "REF030".to_owned(),
//!         host: host.to_owned(),
//!         port: 20001,
//!         protocol: ReflectorProtocol::DPlus,
//!     },
//!     source,
//! };
//! let merged = merge_directories(vec![
//!     entry("192.0.2.30", DirectorySource::DPlusAuth),
//!     entry("ref030.example.org", DirectorySource::Bundled),
//! ]);
//! let hosts: Vec<&str> = merged.iter().map(|entry| entry.reflector.host.as_str()).collect();
//! assert_eq!(hosts, ["192.0.2.30"], "the login server counts");
//! ```
//!
//! [`dstar_gateway_core::hosts`] reads, checks and merges the lists.

use std::sync::LazyLock;

use dstar_gateway_core::ProtocolKind;
use dstar_gateway_core::hosts::{
    HostDirectory, HostEndpoint, HostEntry, HostEntryError, HostName, HostSource, parse_hosts_file,
};

/// Protocol that a reflector speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReflectorProtocol {
    /// `DPlus`, of `REF` reflectors. It needs a login with a registered callsign.
    DPlus,
    /// `DExtra`, of `XRF` and `XLX` reflectors.
    DExtra,
    /// DCS, of `DCS` reflectors.
    Dcs,
}

impl From<ReflectorProtocol> for ProtocolKind {
    fn from(value: ReflectorProtocol) -> Self {
        match value {
            ReflectorProtocol::DPlus => Self::DPlus,
            ReflectorProtocol::DExtra => Self::DExtra,
            ReflectorProtocol::Dcs => Self::Dcs,
        }
    }
}

impl From<ProtocolKind> for ReflectorProtocol {
    fn from(value: ProtocolKind) -> Self {
        match value {
            ProtocolKind::DPlus => Self::DPlus,
            ProtocolKind::DExtra => Self::DExtra,
            ProtocolKind::Dcs => Self::Dcs,
        }
    }
}

/// A reflector and where to reach it.
///
/// The app can put anything into it, also what a person has entered.
/// `ReflectorConnectionConfig` checks it before a link.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reflector {
    /// Name in capital letters, such as `REF030`, `XRF030` or `DCS001`.
    pub name: String,
    /// Host name or IP address, without a port.
    pub host: String,
    /// UDP port: usually 20001 for `DPlus`, 30001 for `DExtra` and 30051 for DCS.
    pub port: u16,
    /// Protocol that the reflector speaks on this port.
    pub protocol: ReflectorProtocol,
}

impl From<&HostEntry> for Reflector {
    fn from(entry: &HostEntry) -> Self {
        Self {
            name: entry.name.to_string(),
            host: entry.endpoint.address.to_string(),
            port: entry.endpoint.port.get(),
            protocol: entry.protocol.into(),
        }
    }
}

/// The bundled hosts files, one for each protocol.
const BUNDLED_FILES: [(ProtocolKind, &str); 3] = [
    (ProtocolKind::DPlus, include_str!("../data/DPlus_Hosts.txt")),
    (
        ProtocolKind::DExtra,
        include_str!("../data/DExtra_Hosts.txt"),
    ),
    (ProtocolKind::Dcs, include_str!("../data/DCS_Hosts.txt")),
];

static BUNDLED_REFLECTORS: LazyLock<Vec<Reflector>> = LazyLock::new(|| {
    let mut directory = HostDirectory::new();
    for (protocol, file) in BUNDLED_FILES {
        match parse_hosts_file(file, protocol) {
            Ok(entries) => directory.extend(entries),
            Err(error) => tracing::error!(%protocol, %error, "bundled hosts file not used"),
        }
    }
    directory.iter().map(Reflector::from).collect()
});

/// Return the reflectors that come with the library, sorted by name.
///
/// A name has one entry for each protocol.
#[must_use]
pub fn default_reflectors() -> Vec<Reflector> {
    BUNDLED_REFLECTORS.clone()
}

/// Where an entry of the list comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectorySource {
    /// It came with the library.
    Bundled,
    /// The `DPlus` login server sent it.
    DPlusAuth,
}

/// A reflector, and where its entry comes from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryEntry {
    /// The reflector.
    pub reflector: Reflector,
    /// Where the entry comes from.
    pub source: DirectorySource,
}

impl DirectoryEntry {
    fn checked(&self) -> Result<HostEntry, HostEntryError> {
        let reflector = &self.reflector;
        Ok(HostEntry {
            name: HostName::new(&reflector.name)?,
            protocol: reflector.protocol.into(),
            endpoint: HostEndpoint::from_parts(&reflector.host, &reflector.port.to_string())?,
            source: match self.source {
                DirectorySource::Bundled => HostSource::Local,
                DirectorySource::DPlusAuth => HostSource::DPlusAuth,
            },
        })
    }

    /// `None` for an entry of the XLX registry: its addresses cannot be trusted
    /// and never reach the app.
    fn from_host(entry: &HostEntry) -> Option<Self> {
        let source = match entry.source {
            HostSource::XlxDirectory => return None,
            HostSource::Local => DirectorySource::Bundled,
            HostSource::DPlusAuth => DirectorySource::DPlusAuth,
        };
        Some(Self {
            reflector: entry.into(),
            source,
        })
    }
}

/// Make one list of all entries, sorted by name.
///
/// A name stays once for each protocol, in capital letters. Between two entries
/// for it, these rules decide, in this order:
///
/// 1. The entry of the login server counts, not the one that came with the
///    library.
/// 2. The entry with a host name counts, not the one with an IP address.
/// 3. The later entry counts.
///
/// An entry with an invalid name, host or port is left out, and the log says
/// so.
#[uniffi::export]
#[must_use]
pub fn merge_directories(entries: Vec<DirectoryEntry>) -> Vec<DirectoryEntry> {
    let mut directory = HostDirectory::new();
    for entry in entries {
        match entry.checked() {
            Ok(host) => directory.insert(host),
            Err(error) => {
                tracing::warn!(name = %entry.reflector.name, %error, "directory entry dropped");
            }
        }
    }
    directory
        .iter()
        .filter_map(DirectoryEntry::from_host)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn entry(
        name: &str,
        host: &str,
        protocol: ReflectorProtocol,
        source: DirectorySource,
    ) -> DirectoryEntry {
        DirectoryEntry {
            reflector: Reflector {
                name: name.to_owned(),
                host: host.to_owned(),
                port: 20001,
                protocol,
            },
            source,
        }
    }

    #[test]
    fn the_login_server_counts_before_the_bundled_files() {
        let bundled = entry(
            "REF030",
            "bundled.example",
            ReflectorProtocol::DPlus,
            DirectorySource::Bundled,
        );
        let listed = entry(
            "REF030",
            "192.0.2.30",
            ReflectorProtocol::DPlus,
            DirectorySource::DPlusAuth,
        );
        for entries in [
            vec![bundled.clone(), listed.clone()],
            vec![listed.clone(), bundled],
        ] {
            assert_eq!(
                merge_directories(entries),
                std::slice::from_ref(&listed),
                "the login server counts, in any order"
            );
        }
    }

    #[test]
    fn merged_entries_are_sorted_and_invalid_ones_dropped() {
        let row = |name: &str, host: &str, protocol| {
            entry(name, host, protocol, DirectorySource::Bundled)
        };
        let mut no_port = row("REF004", "host.example", ReflectorProtocol::DPlus);
        no_port.reflector.port = 0;
        let merged = merge_directories(vec![
            row("XRF030", "a.example", ReflectorProtocol::DExtra),
            row("REF001", "not a host", ReflectorProtocol::DPlus),
            row("no name", "host.example", ReflectorProtocol::DPlus),
            no_port,
            row("REF030", "b.example", ReflectorProtocol::Dcs),
            row("REF030", "b.example", ReflectorProtocol::DPlus),
        ]);
        let names: Vec<(&str, ReflectorProtocol)> = merged
            .iter()
            .map(|entry| (entry.reflector.name.as_str(), entry.reflector.protocol))
            .collect();
        assert_eq!(
            names,
            [
                ("REF030", ReflectorProtocol::DPlus),
                ("REF030", ReflectorProtocol::Dcs),
                ("XRF030", ReflectorProtocol::DExtra),
            ]
        );
    }

    #[test]
    fn every_line_of_the_bundled_files_counts() -> TestResult {
        let mut names = std::collections::BTreeSet::new();
        for (protocol, file) in BUNDLED_FILES {
            let entries = parse_hosts_file(file, protocol)
                .map_err(|error| format!("bundled {protocol} file: {error}"))?;
            assert!(!entries.is_empty(), "the {protocol} file has entries");
            for entry in entries {
                let _new = names.insert((entry.name, entry.protocol));
            }
        }
        let reflectors = default_reflectors();
        assert_eq!(
            reflectors.len(),
            names.len(),
            "one reflector for each name and protocol"
        );
        assert!(
            reflectors.is_sorted_by(|a, b| a.name <= b.name),
            "sorted by name"
        );
        for reflector in &reflectors {
            let protocol = ProtocolKind::from(reflector.protocol);
            assert_eq!(
                reflector.port,
                protocol.default_port().get(),
                "port of {}",
                reflector.name
            );
        }
        Ok(())
    }

    #[test]
    fn a_dns_name_counts_before_an_address_in_the_bundled_files() {
        // The files list some reflectors twice: XRF000 has its DNS name last,
        // DCS006 has its address last.
        let reflectors = default_reflectors();
        for (name, protocol, host) in [
            ("DCS006", ReflectorProtocol::Dcs, "dcs006.xreflector.net"),
            ("XRF000", ReflectorProtocol::DExtra, "000.xreflector.org"),
        ] {
            let found: Vec<&str> = reflectors
                .iter()
                .filter(|reflector| reflector.name == name && reflector.protocol == protocol)
                .map(|reflector| reflector.host.as_str())
                .collect();
            assert_eq!(found, [host], "host of {name}");
        }
    }

    #[test]
    fn protocols_convert_both_ways() {
        for protocol in ProtocolKind::ALL {
            let foreign = ReflectorProtocol::from(protocol);
            assert_eq!(ProtocolKind::from(foreign), protocol, "{foreign:?}");
        }
    }
}
