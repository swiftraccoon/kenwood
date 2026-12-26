//! Entries of host lists, and the directory that merges them.

use std::collections::BTreeMap;
use std::collections::btree_map::{Entry, IntoValues, Values};
use std::fmt;

use super::{HostEndpoint, HostName};
use crate::types::ProtocolKind;

/// List that a reflector entry comes from, in rising order of trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostSource {
    /// The XLX registry. Reflectors register themselves, and the registry is
    /// served over unauthenticated HTTP: do not connect to its addresses
    /// without a check of their own.
    XlxDirectory,
    /// A list on this computer: a hosts file, or entries that a program brings
    /// along.
    Local,
    /// The answer of the `DPlus` login server, which keeps the list of the
    /// `REF` reflectors.
    DPlusAuth,
}

impl fmt::Display for HostSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::XlxDirectory => "XLX registry",
            Self::Local => "local list",
            Self::DPlusAuth => "DPlus login server",
        })
    }
}

/// One reflector of a host list.
///
/// A reflector that speaks several protocols has one entry for each of them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostEntry {
    /// Name in the list, such as `REF030`.
    pub name: HostName,
    /// Protocol that the reflector speaks at this endpoint.
    pub protocol: ProtocolKind,
    /// Host address and UDP port.
    pub endpoint: HostEndpoint,
    /// List that the entry comes from.
    pub source: HostSource,
}

impl HostEntry {
    /// Rank by which [`HostDirectory::insert`] chooses between two entries.
    const fn rank(&self) -> (HostSource, bool) {
        (self.source, self.endpoint.address.ip().is_none())
    }
}

/// Reflectors of several host lists, sorted by name and then by protocol.
///
/// The directory holds one entry for each name and protocol.
/// [`HostDirectory::insert`] chooses between two; collecting and extending
/// follow the same rule, so the order of the lists does not matter unless two
/// entries are equally good.
///
/// ```
/// use dstar_gateway_core::ProtocolKind;
/// use dstar_gateway_core::hosts::{HostDirectory, HostSource, parse_hosts_file};
///
/// let directory: HostDirectory = parse_hosts_file(
///     "# name  address            port\n\
///      REF030  reflector.example  20001\n\
///      REF030  192.0.2.30\n\
///      REF001  192.0.2.1\n",
///     ProtocolKind::DPlus,
/// )?
/// .into_iter()
/// .collect();
///
/// let names: Vec<&str> = directory.iter().map(|entry| entry.name.as_str()).collect();
/// assert_eq!(names, ["REF001", "REF030"]);
///
/// let entry = directory
///     .get(&"ref030".parse()?, ProtocolKind::DPlus)
///     .ok_or("no such reflector")?;
/// assert_eq!(entry.endpoint.to_string(), "reflector.example:20001");
/// assert_eq!(entry.source, HostSource::Local);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct HostDirectory {
    entries: BTreeMap<(HostName, ProtocolKind), HostEntry>,
}

impl HostDirectory {
    /// Creates an empty directory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Adds an entry unless the directory has a better one for the same name
    /// and protocol.
    ///
    /// The entry from the more trusted [`HostSource`] is better. Between equal
    /// sources a DNS name is better than an IP address, because it stays right
    /// when the reflector moves. Between equally good entries the new one
    /// replaces the old one.
    pub fn insert(&mut self, entry: HostEntry) {
        match self.entries.entry((entry.name.clone(), entry.protocol)) {
            Entry::Vacant(place) => {
                let _entry = place.insert(entry);
            }
            Entry::Occupied(mut held) => {
                if entry.rank() >= held.get().rank() {
                    let _replaced = held.insert(entry);
                }
            }
        }
    }

    /// Entry of a reflector for one protocol.
    #[must_use]
    pub fn get(&self, name: &HostName, protocol: ProtocolKind) -> Option<&HostEntry> {
        self.entries.get(&(name.clone(), protocol))
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True without any entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entries in their order.
    pub fn iter(&self) -> Values<'_, (HostName, ProtocolKind), HostEntry> {
        self.entries.values()
    }
}

impl<'a> IntoIterator for &'a HostDirectory {
    type Item = &'a HostEntry;
    type IntoIter = Values<'a, (HostName, ProtocolKind), HostEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for HostDirectory {
    type Item = HostEntry;
    type IntoIter = IntoValues<(HostName, ProtocolKind), HostEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_values()
    }
}

impl Extend<HostEntry> for HostDirectory {
    fn extend<T: IntoIterator<Item = HostEntry>>(&mut self, entries: T) {
        for entry in entries {
            self.insert(entry);
        }
    }
}

impl FromIterator<HostEntry> for HostDirectory {
    fn from_iter<T: IntoIterator<Item = HostEntry>>(entries: T) -> Self {
        let mut directory = Self::new();
        directory.extend(entries);
        directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn entry(
        name: &str,
        address: &str,
        source: HostSource,
    ) -> Result<HostEntry, Box<dyn std::error::Error>> {
        Ok(HostEntry {
            name: name.parse()?,
            protocol: ProtocolKind::DPlus,
            endpoint: HostEndpoint::from_parts(address, "20001")?,
            source,
        })
    }

    #[test]
    fn the_better_entry_stays_whatever_the_order() -> TestResult {
        // From the best to the worst.
        let ranked = [
            entry("REF030", "192.0.2.1", HostSource::DPlusAuth)?,
            entry("REF030", "local.example", HostSource::Local)?,
            entry("REF030", "192.0.2.2", HostSource::Local)?,
            entry("REF030", "registry.example", HostSource::XlxDirectory)?,
        ];
        for (index, better) in ranked.iter().enumerate() {
            for worse in ranked.iter().skip(index + 1) {
                for order in [[better, worse], [worse, better]] {
                    let directory: HostDirectory = order.into_iter().cloned().collect();
                    assert_eq!(
                        directory.iter().collect::<Vec<_>>(),
                        [better],
                        "{better:?} against {worse:?}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_newer_of_two_equal_entries_stays() -> TestResult {
        for (first, second) in [
            ("192.0.2.1", "192.0.2.2"),
            ("first.example", "second.example"),
        ] {
            let mut directory = HostDirectory::new();
            directory.insert(entry("REF030", first, HostSource::Local)?);
            directory.extend([entry("ref030", second, HostSource::Local)?]);
            let held: Vec<String> = directory
                .iter()
                .map(|entry| entry.endpoint.address.to_string())
                .collect();
            assert_eq!(held, [second], "{first} before {second}");
        }
        Ok(())
    }

    #[test]
    fn entries_are_sorted_and_a_name_may_have_several_protocols() -> TestResult {
        let mut dcs = entry("XLX307", "192.0.2.1", HostSource::Local)?;
        dcs.protocol = ProtocolKind::Dcs;
        let mut dextra = dcs.clone();
        dextra.protocol = ProtocolKind::DExtra;
        let dplus = entry("REF030", "192.0.2.2", HostSource::Local)?;

        let directory: HostDirectory = [dcs.clone(), dextra.clone(), dplus.clone()]
            .into_iter()
            .collect();
        assert_eq!(directory.len(), 3, "one entry for each protocol");
        assert_eq!(
            directory.get(&dcs.name, ProtocolKind::Dcs),
            Some(&dcs),
            "found by name and protocol"
        );
        assert_eq!(
            directory.get(&dcs.name, ProtocolKind::DPlus),
            None,
            "the protocol belongs to the key"
        );
        assert_eq!(
            directory.into_iter().collect::<Vec<_>>(),
            [dplus, dextra, dcs],
            "by name, then by protocol"
        );
        Ok(())
    }
}
