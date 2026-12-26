//! The files with the addresses of reflectors and repeaters, in the folder
//! `DV_HOST` of the microSD card.
//!
//! The radio's manual describes two of them. One names reflectors by type and
//! number, the other one names repeaters by callsign:
//!
//! ```
//! use kenwood_tmd750::HostAddress;
//! use kenwood_tmd750::file::{ReflectorHostEntry, parse_dv_host, write_dv_host};
//!
//! let file = b"# My reflectors\nREF001\t192.0.2.1\nREF002, host.example.org\n";
//! let mut hosts: Vec<ReflectorHostEntry> = parse_dv_host(file)?;
//! let first = hosts.first().ok_or("the file has no entry")?;
//! assert_eq!(first.reflector(), "REF001");
//! assert_eq!(first.address().to_string(), "192.0.2.1");
//!
//! let address = HostAddress::parse("192.0.2.3")?;
//! hosts.push(ReflectorHostEntry::new("REF003", address)?);
//! let _file = write_dv_host(&hosts)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Format
//!
//! Each line has a name and an address, with tabs, spaces or a comma between
//! them. The address is an IPv4 or IPv6 address or the name of a host. Empty
//! lines and those that begin with `#` are skipped.
//!
//! A file can be UTF-8, or UTF-16LE with a byte-order mark. [`write_dv_host`]
//! writes UTF-8 with a tab. The radio loads only files whose name ends in
//! `.txt`.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// The address of a reflector or repeater.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostAddress {
    /// An IPv4 or IPv6 address.
    Ip(IpAddr),
    /// The name of a host, such as `host.example.org`.
    Hostname(String),
}

impl HostAddress {
    /// The IP address or the name of a host that `text` is.
    ///
    /// The name has parts of 1 to 63 letters, digits and hyphens with dots
    /// between them, up to 253 characters in all. No part begins or ends with a
    /// hyphen. A dot after the last part is accepted.
    ///
    /// # Errors
    ///
    /// Returns [`DvHostError::InvalidHostAddress`] for any other text.
    pub fn parse(text: &str) -> Result<Self, DvHostError> {
        if let Ok(address) = text.parse::<IpAddr>() {
            return Ok(Self::Ip(address));
        }
        if valid_hostname(text) {
            Ok(Self::Hostname(text.to_owned()))
        } else {
            Err(DvHostError::InvalidHostAddress {
                address: text.to_owned(),
            })
        }
    }

    /// The host with this name, even if it looks like an IPv4 address.
    ///
    /// # Errors
    ///
    /// Returns [`DvHostError::InvalidHostAddress`] for a text that is no name of
    /// a host, as described at [`Self::parse`].
    pub fn hostname(name: &str) -> Result<Self, DvHostError> {
        if valid_hostname(name) {
            Ok(Self::Hostname(name.to_owned()))
        } else {
            Err(DvHostError::InvalidHostAddress {
                address: name.to_owned(),
            })
        }
    }

    /// The IP address, or `None` for the name of a host.
    #[must_use]
    pub const fn as_ip(&self) -> Option<IpAddr> {
        match self {
            Self::Ip(address) => Some(*address),
            Self::Hostname(_) => None,
        }
    }

    /// The name of the host, or `None` for an IP address.
    #[must_use]
    pub fn as_hostname(&self) -> Option<&str> {
        match self {
            Self::Ip(_) => None,
            Self::Hostname(name) => Some(name),
        }
    }

    /// Whether this is an IP address.
    #[must_use]
    pub const fn is_ip(&self) -> bool {
        matches!(self, Self::Ip(_))
    }
}

impl fmt::Display for HostAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(address) => write!(formatter, "{address}"),
            Self::Hostname(name) => formatter.write_str(name),
        }
    }
}

impl FromStr for HostAddress {
    type Err = DvHostError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl From<IpAddr> for HostAddress {
    fn from(address: IpAddr) -> Self {
        Self::Ip(address)
    }
}

/// A reflector and its address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflectorHostEntry {
    reflector: String,
    address: HostAddress,
}

impl ReflectorHostEntry {
    /// The entry of the reflector with this type and number, such as `REF001`.
    ///
    /// # Errors
    ///
    /// Returns [`DvHostError::InvalidEntryKey`] for a name that is empty or has
    /// a space, a comma or a character that is not printable ASCII.
    pub fn new(reflector: &str, address: impl Into<HostAddress>) -> Result<Self, DvHostError> {
        if !valid_key(reflector) {
            return Err(DvHostError::InvalidEntryKey {
                key: reflector.to_owned(),
            });
        }
        Ok(Self {
            reflector: reflector.to_owned(),
            address: address.into(),
        })
    }

    /// Its type and number, such as `REF001`.
    #[must_use]
    pub fn reflector(&self) -> &str {
        &self.reflector
    }

    /// Its address.
    #[must_use]
    pub const fn address(&self) -> &HostAddress {
        &self.address
    }

    /// Its address, or `None` if it is the name of a host.
    #[must_use]
    pub const fn ip(&self) -> Option<IpAddr> {
        self.address.as_ip()
    }

    /// The name of its host, or `None` if its address is an IP address.
    #[must_use]
    pub fn hostname(&self) -> Option<&str> {
        self.address.as_hostname()
    }
}

/// A repeater and its address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterHostEntry {
    callsign: String,
    address: HostAddress,
}

impl RepeaterHostEntry {
    /// The entry of the repeater with this callsign.
    ///
    /// # Errors
    ///
    /// Returns [`DvHostError::InvalidEntryKey`] for a callsign that is empty or
    /// has a space, a comma or a character that is not printable ASCII.
    pub fn new(callsign: &str, address: impl Into<HostAddress>) -> Result<Self, DvHostError> {
        if !valid_key(callsign) {
            return Err(DvHostError::InvalidEntryKey {
                key: callsign.to_owned(),
            });
        }
        Ok(Self {
            callsign: callsign.to_owned(),
            address: address.into(),
        })
    }

    /// Its callsign.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }

    /// Its address.
    #[must_use]
    pub const fn address(&self) -> &HostAddress {
        &self.address
    }

    /// Its address, or `None` if it is the name of a host.
    #[must_use]
    pub const fn ip(&self) -> Option<IpAddr> {
        self.address.as_ip()
    }

    /// The name of its host, or `None` if its address is an IP address.
    #[must_use]
    pub fn hostname(&self) -> Option<&str> {
        self.address.as_hostname()
    }
}

/// What a line of a file stands for: a [`ReflectorHostEntry`] or a
/// [`RepeaterHostEntry`].
pub trait DvHostEntry: Sized {
    /// The type and number of the reflector, or the callsign of the repeater.
    fn key(&self) -> &str;

    /// The address.
    fn address(&self) -> &HostAddress;

    /// The entry with this name and this address.
    ///
    /// # Errors
    ///
    /// Returns [`DvHostError::InvalidEntryKey`] for a name that a line cannot
    /// have.
    fn from_parts(key: &str, address: HostAddress) -> Result<Self, DvHostError>;
}

impl DvHostEntry for ReflectorHostEntry {
    fn key(&self) -> &str {
        self.reflector()
    }

    fn address(&self) -> &HostAddress {
        self.address()
    }

    fn from_parts(key: &str, address: HostAddress) -> Result<Self, DvHostError> {
        Self::new(key, address)
    }
}

impl DvHostEntry for RepeaterHostEntry {
    fn key(&self) -> &str {
        self.callsign()
    }

    fn address(&self) -> &HostAddress {
        self.address()
    }

    fn from_parts(key: &str, address: HostAddress) -> Result<Self, DvHostError> {
        Self::new(key, address)
    }
}

/// Read a file. The type of the entries says which of the two it is.
///
/// # Errors
///
/// Returns [`DvHostError::InvalidUtf8`] or [`DvHostError::InvalidUtf16`] for a
/// file that is no text, [`DvHostError::FieldCount`] for a line with more or
/// less than a name and an address, and [`DvHostError::InvalidKey`] or
/// [`DvHostError::InvalidAddress`] for a line with a wrong one.
pub fn parse_dv_host<E: DvHostEntry>(file: &[u8]) -> Result<Vec<E>, DvHostError> {
    let text = decode(file)?;
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = trimmed
            .split(['\t', ' ', ','])
            .filter(|field| !field.is_empty())
            .collect();
        let [key, address_text] = fields.as_slice() else {
            return Err(DvHostError::FieldCount {
                line: line_number,
                fields: fields.len(),
            });
        };
        if !valid_key(key) {
            return Err(DvHostError::InvalidKey {
                line: line_number,
                key: (*key).to_owned(),
            });
        }
        let address =
            HostAddress::parse(address_text).map_err(|_invalid| DvHostError::InvalidAddress {
                line: line_number,
                address: (*address_text).to_owned(),
            })?;
        let entry = E::from_parts(key, address).map_err(|_invalid| DvHostError::InvalidKey {
            line: line_number,
            key: (*key).to_owned(),
        })?;
        entries.push(entry);
    }
    Ok(entries)
}

/// Write a file with these entries.
///
/// # Errors
///
/// Returns [`DvHostError::InvalidEntryKey`] for a [`DvHostEntry::key`] that a
/// line cannot have. Those of [`ReflectorHostEntry`] and [`RepeaterHostEntry`]
/// were checked when the entry was made.
pub fn write_dv_host<E: DvHostEntry>(entries: &[E]) -> Result<Vec<u8>, DvHostError> {
    let mut text = String::new();
    for entry in entries {
        let key = entry.key();
        if !valid_key(key) {
            return Err(DvHostError::InvalidEntryKey {
                key: key.to_owned(),
            });
        }
        text.push_str(key);
        text.push('\t');
        text.push_str(&entry.address().to_string());
        text.push('\n');
    }
    Ok(text.into_bytes())
}

/// Whether a line can have `key` as its name.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b',')
}

/// Whether `name` is the name of a host, as described at
/// [`HostAddress::parse`].
fn valid_hostname(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

/// The text of a file, without its byte-order mark.
fn decode(file: &[u8]) -> Result<String, DvHostError> {
    if let Some(rest) = file.strip_prefix(&[0xFF, 0xFE]) {
        let (pairs, remainder) = rest.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(DvHostError::InvalidUtf16);
        }
        let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
        String::from_utf16(&units).map_err(|_| DvHostError::InvalidUtf16)
    } else {
        let rest = file.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(file);
        Ok(std::str::from_utf8(rest)?.to_owned())
    }
}

/// What is wrong with a file or with an entry for one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DvHostError {
    /// The file is not UTF-8.
    #[error("DV_HOST file is not UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    /// The file is not valid UTF-16LE.
    #[error("DV_HOST file is not valid UTF-16LE")]
    InvalidUtf16,
    /// A line has more or less than a name and an address.
    #[error("line {line} has {fields} fields; expected 2")]
    FieldCount {
        /// The number of the line, counted from 1.
        line: usize,
        /// How many parts it has.
        fields: usize,
    },
    /// The name in a line has a character that is not printable ASCII.
    #[error("line {line} has invalid host name {key:?}")]
    InvalidKey {
        /// The number of the line, counted from 1.
        line: usize,
        /// The name.
        key: String,
    },
    /// The address in a line is neither an IP address nor the name of a host.
    #[error("line {line} has invalid address {address:?}")]
    InvalidAddress {
        /// The number of the line, counted from 1.
        line: usize,
        /// The address.
        address: String,
    },
    /// The text is neither an IP address nor the name of a host.
    #[error("{address:?} is not an IP address or DNS hostname")]
    InvalidHostAddress {
        /// The text.
        address: String,
    },
    /// The name for an entry is empty, or has a space, a comma or a character
    /// that is not printable ASCII.
    #[error("host name {key:?} is not non-empty graphic ASCII without a comma")]
    InvalidEntryKey {
        /// The name.
        key: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn host_address_accepts_ips_and_hostnames() -> TestResult {
        let ip = HostAddress::parse("192.0.2.1")?;
        assert!(ip.is_ip());
        assert_eq!(ip.as_hostname(), None);
        let host = HostAddress::parse("ref001.dstargateway.org")?;
        assert!(!host.is_ip());
        assert_eq!(host.as_hostname(), Some("ref001.dstargateway.org"));
        assert!(HostAddress::parse("bad!host").is_err());
        Ok(())
    }
}
