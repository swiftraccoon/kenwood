//! The address of a host, without a port.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// A DNS name or an IP address.
///
/// ```
/// use dstar_gateway_core::hosts::HostAddress;
///
/// let name: HostAddress = "reflector.example".parse()?;
/// assert_eq!(name.dns_name(), Some("reflector.example"));
/// let ip: HostAddress = "2001:db8::1".parse()?;
/// assert!(ip.ip().is_some_and(|ip| ip.is_ipv6()));
/// # Ok::<(), dstar_gateway_core::hosts::HostAddressError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostAddress(Address);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Address {
    Ip(IpAddr),
    Dns(String),
}

impl HostAddress {
    /// The IP address, or `None` for a name.
    #[must_use]
    pub const fn ip(&self) -> Option<IpAddr> {
        match self.0 {
            Address::Ip(ip) => Some(ip),
            Address::Dns(_) => None,
        }
    }

    /// The name as it was given, with a dot at its end if it had one, or `None`
    /// for an IP address.
    #[must_use]
    pub fn dns_name(&self) -> Option<&str> {
        match &self.0 {
            Address::Dns(name) => Some(name),
            Address::Ip(_) => None,
        }
    }
}

/// Reads a DNS name or an IP address, which may stand in brackets. Nothing is
/// resolved.
///
/// - A name has up to 253 characters and may end with a dot. The parts between
///   the dots have 1 to 63 letters, digits and hyphens each. No part begins or
///   ends with a hyphen, and the last one has a letter (RFC 1035 section 2.3.1,
///   RFC 1123 section 2.1). One part alone is a name, too.
/// - An IPv6 address has no scope such as `%2`.
///
/// # Errors
///
/// [`HostAddressError`], with the place in the name.
impl FromStr for HostAddress {
    type Err = HostAddressError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let literal = value
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'));
        if let Ok(ip) = literal.unwrap_or(value).parse::<IpAddr>() {
            return Ok(Self(Address::Ip(ip)));
        }
        let name = value.strip_suffix('.').unwrap_or(value);
        if name.is_empty() {
            return Err(HostAddressError::Empty);
        }
        if name.len() > 253 {
            return Err(HostAddressError::NameTooLong { bytes: name.len() });
        }
        for (index, label) in name.split('.').enumerate() {
            if label.is_empty() {
                return Err(HostAddressError::EmptyLabel { index });
            }
            if label.len() > 63 {
                return Err(HostAddressError::LabelTooLong {
                    index,
                    bytes: label.len(),
                });
            }
            if let Some((offset, byte)) = label
                .bytes()
                .enumerate()
                .find(|(_, byte)| !byte.is_ascii_alphanumeric() && *byte != b'-')
            {
                return Err(HostAddressError::InvalidByte {
                    index,
                    offset,
                    byte,
                });
            }
            if label.starts_with('-') || label.ends_with('-') {
                return Err(HostAddressError::HyphenAtEdge { index });
            }
        }
        if name
            .rsplit('.')
            .next()
            .is_some_and(|label| !label.bytes().any(|byte| byte.is_ascii_alphabetic()))
        {
            return Err(HostAddressError::NonalphabeticTopLabel);
        }
        Ok(Self(Address::Dns(value.to_owned())))
    }
}

impl From<IpAddr> for HostAddress {
    fn from(value: IpAddr) -> Self {
        Self(Address::Ip(value))
    }
}

impl fmt::Display for HostAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Address::Ip(ip) => fmt::Display::fmt(ip, formatter),
            Address::Dns(name) => formatter.write_str(name),
        }
    }
}

/// Why a text is no [`HostAddress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostAddressError {
    /// There is no text, or only a dot.
    #[error("host address is empty")]
    Empty,
    /// The name has more than 253 characters.
    #[error("hostname has {bytes} bytes; at most 253 are supported")]
    NameTooLong {
        /// Bytes in the name, without a dot at its end.
        bytes: usize,
    },
    /// A part between two dots, or in front of the first one, is empty.
    #[error("hostname label {index} is empty")]
    EmptyLabel {
        /// Number of the part, counted from 0.
        index: usize,
    },
    /// A part between the dots has more than 63 characters.
    #[error("hostname label {index} has {bytes} bytes; at most 63 are supported")]
    LabelTooLong {
        /// Number of the part, counted from 0.
        index: usize,
        /// Bytes in the part.
        bytes: usize,
    },
    /// A part has a character that is no ASCII letter, digit or hyphen.
    #[error(
        "byte {byte:#04X} at offset {offset} of hostname label {index} is no letter, digit or hyphen"
    )]
    InvalidByte {
        /// Number of the part, counted from 0.
        index: usize,
        /// Position of its first byte in the part, counted from 0.
        offset: usize,
        /// Its first byte.
        byte: u8,
    },
    /// A part begins or ends with a hyphen.
    #[error("hostname label {index} starts or ends with a hyphen")]
    HyphenAtEdge {
        /// Number of the part, counted from 0.
        index: usize,
    },
    /// The last part of the name has no letter.
    #[error("a hostname's final label must contain an ASCII letter")]
    NonalphabeticTopLabel,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_boundary_distinguishes_literals_names_and_endpoint_syntax()
    -> Result<(), Box<dyn std::error::Error>> {
        let ipv6: HostAddress = "[2001:db8::1]".parse()?;
        assert_eq!(ipv6.ip(), Some("2001:db8::1".parse()?));
        assert_eq!(ipv6.to_string(), "2001:db8::1");
        assert_eq!(
            "9-radio.example.".parse::<HostAddress>()?.dns_name(),
            Some("9-radio.example.")
        );
        for invalid in [
            "",
            ".",
            "bad..example",
            "-bad.example",
            "bad-.example",
            "https://example",
            "example:30001",
            " example",
            "example\n",
            "fe80::1%2",
            "a_b",
            "999.1.1.1",
            "host.123",
            "host.1-2",
        ] {
            assert!(
                invalid.parse::<HostAddress>().is_err(),
                "unexpected accepted address {invalid:?}"
            );
        }
        let label = "a".repeat(63);
        let maximum = format!("{label}.{label}.{label}.{}", "b".repeat(61));
        assert_eq!(maximum.len(), 253);
        assert!(maximum.parse::<HostAddress>().is_ok(), "the longest name");
        assert!(
            format!("{maximum}b").parse::<HostAddress>().is_err(),
            "one character more"
        );
        assert!(
            "a".repeat(64).parse::<HostAddress>().is_err(),
            "a part of 64 characters"
        );
        Ok(())
    }
}
