//! Lists of reflectors: names, addresses and ports.
//!
//! | List | Reader |
//! |---|---|
//! | Hosts file of `ircDDBGateway` or Pi-Star | [`parse_hosts_file`] |
//! | Answer of the `DPlus` login server | [`parse_auth_response`] |
//! | XLX registry (not to be trusted) | [`parse_xlx_directory`] |
//!
//! [`HostDirectory`] merges the entries of all lists. Nothing in this module
//! opens a file or a socket, or resolves a name.
//!
//! [`parse_auth_response`]: crate::codec::dplus::parse_auth_response

use crate::types::ProtocolKind;

pub use address::{HostAddress, HostAddressError};
pub use directory::{HostDirectory, HostEntry, HostSource};
pub use endpoint::{HostEndpoint, HostEndpointError};
pub use name::{HostName, HostNameError};

mod address;
mod directory;
mod endpoint;
mod name;

/// Reads a hosts file, which lists the reflectors of one protocol.
///
/// Every line holds `name address` or `name address port`, separated by
/// whitespace. `#` begins a comment. A line without a port means
/// [`ProtocolKind::default_port`] of `protocol`. The entries come in the order
/// of the file, repeated names included; their source is [`HostSource::Local`].
///
/// # Errors
///
/// [`HostFileError`] tells the first line that is not such an entry. No other
/// line of the file is returned then, and no part of a line is guessed.
pub fn parse_hosts_file(
    content: &str,
    protocol: ProtocolKind,
) -> Result<Vec<HostEntry>, HostFileError> {
    parse_lines(content, HostSource::Local, |_name| Some(protocol))
}

/// Reads the XLX registry as `xlxapi.rlx.lu/api.php?do=GetReflectorHostname`
/// returns it.
///
/// The lines are those of a hosts file. The registry lists a reflector once for
/// each protocol, and the name tells which: see
/// [`ProtocolKind::from_reflector_prefix`]. Lines with another name are
/// skipped. The source of the entries is [`HostSource::XlxDirectory`].
///
/// # Errors
///
/// As [`parse_hosts_file`], for lines whose name tells a protocol.
pub fn parse_xlx_directory(content: &str) -> Result<Vec<HostEntry>, HostFileError> {
    parse_lines(
        content,
        HostSource::XlxDirectory,
        ProtocolKind::from_reflector_prefix,
    )
}

/// Reads the lines for whose name `protocol_of` gives a protocol.
fn parse_lines(
    content: &str,
    source: HostSource,
    protocol_of: impl Fn(&str) -> Option<ProtocolKind>,
) -> Result<Vec<HostEntry>, HostFileError> {
    let mut entries = Vec::new();
    for (index, line) in content.lines().enumerate() {
        let data = line.split_once('#').map_or(line, |(data, _comment)| data);
        let fields: Vec<&str> = data.split_whitespace().collect();
        let Some(protocol) = fields.first().and_then(|name| protocol_of(name)) else {
            continue;
        };
        entries.push(
            parse_entry(&fields, protocol, source).map_err(|error| HostFileError {
                line: index + 1,
                error,
            })?,
        );
    }
    Ok(entries)
}

fn parse_entry(
    fields: &[&str],
    protocol: ProtocolKind,
    source: HostSource,
) -> Result<HostEntry, HostEntryError> {
    let (name, endpoint) = match *fields {
        [name, address] => (
            name,
            HostEndpoint {
                address: address.parse().map_err(HostEndpointError::Address)?,
                port: protocol.default_port(),
            },
        ),
        [name, address, port] => (name, HostEndpoint::from_parts(address, port)?),
        _ => {
            return Err(HostEntryError::FieldCount { got: fields.len() });
        }
    };
    Ok(HostEntry {
        name: HostName::new(name)?,
        protocol,
        endpoint,
        source,
    })
}

/// A line of a host list that is no entry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line} of the host list: {error}")]
pub struct HostFileError {
    line: usize,
    #[source]
    error: HostEntryError,
}

impl HostFileError {
    /// Number of the line, counted from 1.
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    /// What is wrong with the line.
    #[must_use]
    pub const fn error(&self) -> &HostEntryError {
        &self.error
    }
}

/// Reason why a line of a host list is no entry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostEntryError {
    /// The line has one field or more than three.
    #[error("expected name, address and perhaps a port, found {got} fields")]
    FieldCount {
        /// Number of fields between whitespace.
        got: usize,
    },
    /// The first field is no name.
    #[error(transparent)]
    Name(#[from] HostNameError),
    /// The address or the port is wrong.
    #[error(transparent)]
    Endpoint(#[from] HostEndpointError),
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The entries as `name protocol endpoint`.
    fn texts(entries: &[HostEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| format!("{} {} {}", entry.name, entry.protocol, entry.endpoint))
            .collect()
    }

    #[test]
    fn a_hosts_file_has_comments_empty_lines_and_perhaps_ports() -> TestResult {
        let entries = parse_hosts_file(
            "# a comment\n\n\
             XRF012\txrf012.example\n\
             xrf013  192.0.2.13  30201  # another comment\n\
             XRF012  192.0.2.12\n",
            ProtocolKind::DExtra,
        )?;
        assert_eq!(
            texts(&entries),
            [
                "XRF012 DExtra xrf012.example:30001",
                "XRF013 DExtra 192.0.2.13:30201",
                "XRF012 DExtra 192.0.2.12:30001",
            ],
            "every entry in the order of the file"
        );
        assert!(
            entries
                .iter()
                .all(|entry| entry.source == HostSource::Local),
            "a hosts file is a local list"
        );
        Ok(())
    }

    #[test]
    fn a_wrong_line_refuses_the_file_and_is_named() {
        for (line, wrong) in [
            ("REF002", HostEntryError::FieldCount { got: 1 }),
            (
                "REF002 host.example 20001 more",
                HostEntryError::FieldCount { got: 4 },
            ),
            (
                "REF002 host.example port",
                HostEntryError::Endpoint(HostEndpointError::Port {
                    text: "port".to_owned(),
                }),
            ),
            (
                "REF002 host:20001",
                HostEntryError::Endpoint(HostEndpointError::Address(
                    HostAddressError::InvalidByte {
                        index: 0,
                        offset: 4,
                        byte: b':',
                    },
                )),
            ),
            (
                "REF\u{e9} host.example",
                HostEntryError::Name(HostNameError::InvalidByte {
                    index: 3,
                    byte: 0xC3,
                }),
            ),
        ] {
            let result = parse_hosts_file(
                &format!("REF001 host.example 20001\n{line}\n"),
                ProtocolKind::DPlus,
            );
            assert_eq!(
                result,
                Err(HostFileError {
                    line: 2,
                    error: wrong
                }),
                "{line:?}"
            );
        }
    }

    #[test]
    fn the_name_in_the_xlx_registry_tells_the_protocol() -> TestResult {
        let entries = parse_xlx_directory(
            "# XLX live Reflector host file.\n\
             DCS030\t192.0.2.30\n\n\
             # XLX-XRF Reflectors\n\
             XRF030\t192.0.2.30\n\
             REF030\t192.0.2.30\n\
             ABC030\t192.0.2.30\tmore than an entry has\n",
        )?;
        assert_eq!(
            texts(&entries),
            [
                "DCS030 DCS 192.0.2.30:30051",
                "XRF030 DExtra 192.0.2.30:30001",
                "REF030 DPlus 192.0.2.30:20001",
            ],
            "a name without a protocol is skipped"
        );
        assert!(
            entries
                .iter()
                .all(|entry| entry.source == HostSource::XlxDirectory),
            "entries of the registry are marked"
        );
        let result = parse_xlx_directory("DCS001 host.example\nREF001\n");
        assert!(
            matches!(&result, Err(error) if error.line() == 2
                && *error.error() == HostEntryError::FieldCount { got: 1 }),
            "an incomplete line with a known name is not skipped: {result:?}"
        );
        Ok(())
    }
}
