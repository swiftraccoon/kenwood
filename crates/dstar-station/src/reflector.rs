//! The reflector that a station links to.

use std::fmt;
use std::num::NonZeroU16;
use std::str::FromStr;

use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::hosts::{HostAddress, HostDirectory, HostEndpointError, HostName};
use dstar_gateway_core::{
    ClientProtocol, HostEndpoint, Module, ProtocolKind, ReflectorCallsign, RoutingCallsign,
};

use crate::StationCallsign;

/// How many characters the name of a reflector has.
const NAME_LEN: usize = 6;

/// A module of a reflector, and the module of your station that links to it.
///
/// The text form is `REF030C`, in any letter case. `B:REF030C` links from
/// module B of your station; without `B:` it is the module with the letter of
/// the reflector's module. The first letters tell the protocol: `REF` is
/// `DPlus`, `XRF` and `XLX` are `DExtra`, and `DCS` is `DCS`.
///
/// ```
/// use dstar_station::Reflector;
///
/// let reflector: Reflector = "b:ref030c".parse()?;
/// assert_eq!(reflector.to_string(), "B:REF030C");
/// let endpoint = reflector.endpoint().ok_or("no address")?;
/// assert_eq!(endpoint.to_string(), "ref030.dstargateway.org:20001");
///
/// let reflector: Reflector = "XRF012A".parse()?;
/// assert!(reflector.endpoint().is_none());
/// let reflector = reflector.at("xrf012.example.org".parse()?);
/// let endpoint = reflector.endpoint().ok_or("no address")?;
/// assert_eq!(endpoint.to_string(), "xrf012.example.org:30001");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reflector {
    name: RoutingCallsign,
    protocol: ClientProtocol,
    module: Module,
    local_module: Module,
    address: Option<ReflectorAddress>,
}

impl Reflector {
    /// The reflector at this address.
    #[must_use]
    pub fn at(mut self, address: ReflectorAddress) -> Self {
        self.address = Some(address);
        self
    }

    /// The name, such as `REF030`.
    #[must_use]
    pub const fn name(&self) -> RoutingCallsign {
        self.name
    }

    /// The module of the reflector.
    #[must_use]
    pub const fn module(&self) -> Module {
        self.module
    }

    /// The module of your station.
    #[must_use]
    pub const fn local_module(&self) -> Module {
        self.local_module
    }

    /// The protocol of the link.
    #[must_use]
    pub const fn protocol(&self) -> ProtocolKind {
        self.protocol.kind()
    }

    /// The address that was given with [`Self::at`].
    pub(crate) const fn address(&self) -> Option<&ReflectorAddress> {
        self.address.as_ref()
    }

    /// Where the reflector listens, or `None` if that is not known here.
    ///
    /// It is the address of [`Self::at`]. Without one, a REF reflector is known by
    /// its name.
    #[must_use]
    pub fn endpoint(&self) -> Option<HostEndpoint> {
        let given = self.address.as_ref();
        given
            .map(|address| address.with_usual_port(self.protocol()))
            .or_else(|| self.known_endpoint())
    }

    /// Where a REF reflector listens.
    fn known_endpoint(&self) -> Option<HostEndpoint> {
        if self.protocol() != ProtocolKind::DPlus {
            return None;
        }
        let name = self.name.to_string().to_ascii_lowercase();
        let address: ReflectorAddress = format!("{name}.dstargateway.org").parse().ok()?;
        Some(address.with_usual_port(self.protocol()))
    }

    /// The reflector that a radio has dialed.
    pub(crate) fn dialed(reflector: ReflectorCallsign, module: Module) -> Option<Self> {
        let name = dstar_gateway_core::Callsign::from(reflector).try_into();
        Self::new(name.ok()?, reflector.protocol(), module, module)
    }

    /// What a [`Connector`](dstar_gateway::tokio_shell::Connector) needs for a
    /// link to the reflector, or `None` when neither the reflector nor `hosts` has
    /// an address.
    pub(crate) fn target(
        &self,
        callsign: StationCallsign,
        hosts: &HostDirectory,
    ) -> Option<LinkTarget> {
        let endpoint = if self.address.is_some() {
            self.endpoint()
        } else {
            self.listed_endpoint(hosts).or_else(|| self.endpoint())
        };
        Some(LinkTarget {
            protocol: self.protocol,
            endpoint: endpoint?,
            callsign: callsign.into(),
            local_module: self.local_module,
            reflector_module: self.module,
        })
    }

    /// Where the reflector listens by this list.
    fn listed_endpoint(&self, hosts: &HostDirectory) -> Option<HostEndpoint> {
        let name: HostName = self.name.to_string().parse().ok()?;
        let entry = hosts.get(&name, self.protocol())?;
        Some(entry.endpoint.clone())
    }

    fn new(
        name: RoutingCallsign,
        protocol: ProtocolKind,
        module: Module,
        local_module: Module,
    ) -> Option<Self> {
        Some(Self {
            name,
            protocol: ClientProtocol::for_reflector(protocol, name).ok()?,
            module,
            local_module,
            address: None,
        })
    }

    /// Read the text form in capitals.
    fn read(text: &str) -> Option<Self> {
        let (local_module, name) = text
            .split_once(':')
            .map_or((None, text), |(module, name)| (Some(module), name));
        let (name, module) = name.split_at_checked(NAME_LEN)?;
        if !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        let module = module.parse().ok()?;
        let local_module = match local_module {
            Some(module) => module.parse().ok()?,
            None => module,
        };
        let protocol = ProtocolKind::from_reflector_prefix(name)?;
        Self::new(name.parse().ok()?, protocol, module, local_module)
    }
}

/// Why a text is no [`Reflector`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "a reflector is its name with the letter of a module, such as REF030C or XRF012A, and B: in \
     front links from module B"
)]
pub struct ReflectorNameError;

impl FromStr for Reflector {
    type Err = ReflectorNameError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::read(&text.to_ascii_uppercase()).ok_or(ReflectorNameError)
    }
}

/// The text form, without the address.
impl fmt::Display for Reflector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.local_module != self.module {
            write!(formatter, "{}:", self.local_module)?;
        }
        // A radio can dial a shorter name.
        write!(
            formatter,
            "{:NAME_LEN$}{}",
            self.name.to_string(),
            self.module
        )
    }
}

/// Where a reflector is: a DNS name or an IP address, with the UDP port unless
/// it is the usual one.
///
/// The usual port is 20001 for `DPlus`, 30001 for `DExtra` and 30051 for `DCS`.
///
/// ```
/// use dstar_station::ReflectorAddress;
///
/// let name: ReflectorAddress = "xrf012.example.org".parse()?;
/// let with_port: ReflectorAddress = "192.0.2.7:30052".parse()?;
/// let ipv6: ReflectorAddress = "[2001:db8::7]:30001".parse()?;
/// # drop((name, with_port, ipv6));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReflectorAddress {
    host: HostAddress,
    port: Option<NonZeroU16>,
}

impl ReflectorAddress {
    fn with_usual_port(&self, protocol: ProtocolKind) -> HostEndpoint {
        HostEndpoint {
            address: self.host.clone(),
            port: self.port.unwrap_or_else(|| protocol.default_port()),
        }
    }
}

impl FromStr for ReflectorAddress {
    type Err = HostEndpointError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Ok(host) = text.parse() {
            return Ok(Self { host, port: None });
        }
        text.parse().map(HostEndpoint::into)
    }
}

impl From<HostEndpoint> for ReflectorAddress {
    fn from(HostEndpoint { address, port }: HostEndpoint) -> Self {
        Self {
            host: address,
            port: Some(port),
        }
    }
}

#[cfg(test)]
mod tests {
    use dstar_gateway_core::hosts::parse_hosts_file;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn endpoint(reflector: &Reflector) -> Option<String> {
        Some(reflector.endpoint()?.to_string())
    }

    #[test]
    fn a_ref_reflector_needs_no_address() -> TestResult {
        let reflector: Reflector = "ref030c".parse()?;
        assert_eq!(reflector.protocol(), ProtocolKind::DPlus);
        assert_eq!(reflector.name().to_string(), "REF030");
        assert_eq!(
            (reflector.local_module(), reflector.module()),
            (Module::C, Module::C)
        );
        assert_eq!(
            endpoint(&reflector).as_deref(),
            Some("ref030.dstargateway.org:20001")
        );
        let reflector = reflector.at("192.0.2.7".parse()?);
        assert_eq!(endpoint(&reflector).as_deref(), Some("192.0.2.7:20001"));
        Ok(())
    }

    #[test]
    fn other_reflectors_need_an_address() -> TestResult {
        for (text, address, protocol, listens) in [
            (
                "XRF012A",
                "xrf012.example.org",
                ProtocolKind::DExtra,
                "xrf012.example.org:30001",
            ),
            (
                "XLX307A",
                "[2001:db8::7]",
                ProtocolKind::DExtra,
                "[2001:db8::7]:30001",
            ),
            (
                "DCS001A",
                "192.0.2.7:30052",
                ProtocolKind::Dcs,
                "192.0.2.7:30052",
            ),
        ] {
            let reflector: Reflector = text.parse()?;
            assert_eq!(reflector.protocol(), protocol, "{text}");
            assert_eq!(endpoint(&reflector), None, "{text}");
            let reflector = reflector.at(address.parse()?);
            assert_eq!(endpoint(&reflector).as_deref(), Some(listens), "{text}");
        }
        for address in ["", "a:0", "a b", "192.0.2.7:"] {
            let read = address.parse::<ReflectorAddress>();
            assert!(read.is_err(), "{address:?}: {read:?}");
        }
        Ok(())
    }

    #[test]
    fn the_module_of_the_station_can_be_another_one() -> TestResult {
        let reflector: Reflector = "b:ref030c".parse()?;
        assert_eq!(
            (reflector.local_module(), reflector.module()),
            (Module::B, Module::C)
        );
        assert_eq!(reflector.to_string(), "B:REF030C");
        assert_eq!("c:ref030c".parse::<Reflector>()?.to_string(), "REF030C");
        Ok(())
    }

    #[test]
    fn other_texts_are_no_reflector() {
        for text in [
            "",
            "REF030",
            "REF030!",
            "REF0301C",
            "ABC030C",
            "1:REF030C",
            "B:",
            "R\u{c9}F030C",
            "REF 30C",
        ] {
            let read = text.parse::<Reflector>();
            assert_eq!(read, Err(ReflectorNameError), "{text:?}");
        }
    }

    #[test]
    fn a_dialed_reflector_links_from_the_module_with_the_same_letter() -> TestResult {
        for (name, module, shown) in [
            ("REF001", Module::A, "REF001A"),
            ("XLX307", Module::D, "XLX307D"),
            ("REF01", Module::L, "REF01 L"),
        ] {
            let reflector = Reflector::dialed(name.parse()?, module).ok_or("a reflector")?;
            assert_eq!(reflector.to_string(), shown);
            assert_eq!(reflector.local_module(), module, "{shown}");
        }
        Ok(())
    }

    #[test]
    fn the_address_that_was_given_comes_before_the_list_and_the_known_one() -> TestResult {
        let callsign = "N0CALL".parse()?;
        let list = "REF030 192.0.2.30\nREF001 192.0.2.1 20002\n";
        let hosts: HostDirectory = parse_hosts_file(list, ProtocolKind::DPlus)?
            .into_iter()
            .collect();
        for (reflector, listens) in [
            ("REF030C".parse::<Reflector>()?, "192.0.2.30:20001"),
            ("REF001C".parse()?, "192.0.2.1:20002"),
            ("REF002C".parse()?, "ref002.dstargateway.org:20001"),
            (
                "REF030C".parse::<Reflector>()?.at("192.0.2.7".parse()?),
                "192.0.2.7:20001",
            ),
        ] {
            let target = reflector.target(callsign, &hosts).ok_or("no address")?;
            assert_eq!(target.endpoint.to_string(), listens, "{reflector}");
            assert_eq!(target.callsign, callsign.into(), "{reflector}");
        }
        let unknown: Reflector = "XRF030C".parse()?;
        assert_eq!(unknown.target(callsign, &hosts), None, "another protocol");
        Ok(())
    }
}
