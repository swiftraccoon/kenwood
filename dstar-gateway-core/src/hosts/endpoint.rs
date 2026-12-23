//! A host address together with a UDP port.

use std::fmt;
use std::net::{Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::str::FromStr;

use super::{HostAddress, HostAddressError};

/// Where a reflector listens: a host address and a nonzero UDP port.
///
/// The text form is `host:port`, with an IPv6 address in brackets. Nothing here
/// resolves a name.
///
/// ```
/// use dstar_gateway_core::hosts::HostEndpoint;
///
/// let endpoint: HostEndpoint = "[2001:db8::1]:20001".parse()?;
/// assert_eq!(endpoint.port.get(), 20001);
/// assert_eq!(endpoint, HostEndpoint::from_parts("2001:db8::1", "20001")?);
/// assert!("reflector.example".parse::<HostEndpoint>().is_err());
/// # Ok::<(), dstar_gateway_core::hosts::HostEndpointError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostEndpoint {
    /// DNS name or IP address.
    pub address: HostAddress,
    /// UDP port.
    pub port: NonZeroU16,
}

impl HostEndpoint {
    /// Reads an address and a port that are separate texts, as in a form or a
    /// hosts file.
    ///
    /// # Errors
    ///
    /// [`HostEndpointError::Address`] if the address is no [`HostAddress`],
    /// [`HostEndpointError::Port`] unless the port is a decimal number from 1 to
    /// 65535 without a sign.
    pub fn from_parts(address: &str, port: &str) -> Result<Self, HostEndpointError> {
        Ok(Self {
            address: address.parse()?,
            port: Some(port)
                .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| HostEndpointError::Port {
                    text: port.to_owned(),
                })?,
        })
    }
}

impl fmt::Display for HostEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.address.ip() {
            Some(ip) => SocketAddr::new(ip, self.port.get()).fmt(formatter),
            None => write!(formatter, "{}:{}", self.address, self.port),
        }
    }
}

impl FromStr for HostEndpoint {
    type Err = HostEndpointError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (address, port) = value
            .rsplit_once(':')
            .ok_or(HostEndpointError::MissingPort)?;
        if [address, value]
            .iter()
            .any(|text| text.parse::<Ipv6Addr>().is_ok())
        {
            return Err(HostEndpointError::BareIpv6);
        }
        Self::from_parts(address, port)
    }
}

/// Text that names no host with a UDP port.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostEndpointError {
    /// The text has no colon that separates a port.
    #[error("expected a host and a port, such as reflector.example:20001")]
    MissingPort,
    /// An IPv6 address stands in front of the port without brackets.
    #[error("an IPv6 address needs brackets in front of a port")]
    BareIpv6,
    /// The host is neither a DNS name nor an IP address.
    #[error(transparent)]
    Address(#[from] HostAddressError),
    /// The port is not a decimal number from 1 to 65535.
    #[error("UDP port must be a number from 1 to 65535, not {text:?}")]
    Port {
        /// The refused text.
        text: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_text_form_reads_back() -> TestResult {
        for (text, name, port) in [
            ("reflector.example:20001", Some("reflector.example"), 20001),
            ("192.0.2.7:1", None, 1),
            ("[2001:db8::7]:65535", None, 65535),
        ] {
            let endpoint: HostEndpoint = text.parse()?;
            assert_eq!(endpoint.address.dns_name(), name, "host of {text}");
            assert_eq!(endpoint.port.get(), port, "port of {text}");
            assert_eq!(endpoint.to_string(), text, "text form");
        }
        Ok(())
    }

    #[test]
    fn a_wrong_port_is_refused_instead_of_replaced() {
        for port in ["", "0", "65536", "+1", "-1", " 1", "1 ", "0x1", "port"] {
            assert_eq!(
                HostEndpoint::from_parts("reflector.example", port),
                Err(HostEndpointError::Port {
                    text: port.to_owned()
                }),
                "{port:?}"
            );
        }
    }

    #[test]
    fn text_without_an_unambiguous_port_is_refused() {
        for (text, error) in [
            ("reflector.example", HostEndpointError::MissingPort),
            ("::1:20001", HostEndpointError::BareIpv6),
            ("2001:db8::1", HostEndpointError::BareIpv6),
        ] {
            assert_eq!(text.parse::<HostEndpoint>(), Err(error), "{text}");
        }
        for text in [
            ":20001",
            "bad_name:20001",
            "[reflector.example]:20001",
            "https://reflector.example:20001",
        ] {
            let result = text.parse::<HostEndpoint>();
            assert!(
                matches!(result, Err(HostEndpointError::Address(_))),
                "{text}: {result:?}"
            );
        }
    }
}
