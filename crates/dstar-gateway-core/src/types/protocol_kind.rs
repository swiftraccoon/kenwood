//! The three D-STAR reflector protocols as a value.
//!
//! The marker types `DPlus`, `DExtra` and `Dcs` tell the protocols apart at
//! compile time. [`ProtocolKind`] does it where the protocol comes from a list,
//! a form or a file, and in errors and log fields.

use std::num::NonZeroU16;
use std::str::FromStr;
use std::time::Duration;

use checked_newtype::forward_formats;

use super::type_error::TypeError;

const DPLUS_PORT: NonZeroU16 = NonZeroU16::new(20001).unwrap();
const DEXTRA_PORT: NonZeroU16 = NonZeroU16::new(30001).unwrap();
const DCS_PORT: NonZeroU16 = NonZeroU16::new(30051).unwrap();

/// D-STAR reflector protocol.
///
/// The text form is the name; reading it ignores the case of the letters.
///
/// ```
/// use dstar_gateway_core::ProtocolKind;
/// let protocol: ProtocolKind = "dplus".parse()?;
/// assert_eq!(protocol.to_string(), "DPlus");
/// assert_eq!(protocol.default_port().get(), 20001);
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtocolKind {
    /// `DPlus`, spoken by `REF` reflectors. A TCP login comes before the link.
    DPlus,
    /// `DExtra`, spoken by `XRF` and `XLX` reflectors.
    DExtra,
    /// `DCS`, spoken by `DCS` reflectors.
    Dcs,
}

impl ProtocolKind {
    /// All protocols, in their order.
    pub const ALL: [Self; 3] = [Self::DPlus, Self::DExtra, Self::Dcs];

    /// Name of the protocol: `DPlus`, `DExtra` or `DCS`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DPlus => "DPlus",
            Self::DExtra => "DExtra",
            Self::Dcs => "DCS",
        }
    }

    /// UDP port on which a reflector listens unless its entry names another:
    /// 20001 for `DPlus`, 30001 for `DExtra`, 30051 for `DCS`.
    ///
    /// `ircDDBGateway/Common/DStarDefines.h:115-117`; for `DPlus` also
    /// `xlxd/src/main.h:93`.
    #[must_use]
    pub const fn default_port(self) -> NonZeroU16 {
        match self {
            Self::DPlus => DPLUS_PORT,
            Self::DExtra => DEXTRA_PORT,
            Self::Dcs => DCS_PORT,
        }
    }

    /// Time between two keepalive polls of a station: 1 s for `DPlus`, 10 s for
    /// `DExtra`, 5 s for `DCS`.
    ///
    /// `ircDDBGateway/Common/DPlusHandler.cpp:57`, `DExtraHandler.cpp:51` and
    /// `DCSHandler.cpp:54`; for `DPlus` also `xlxd/src/main.h:94`.
    #[must_use]
    pub const fn poll_interval(self) -> Duration {
        Duration::from_secs(match self {
            Self::DPlus => 1,
            Self::DExtra => 10,
            Self::Dcs => 5,
        })
    }

    /// Silence after which a station gives a reflector up: 30 s for `DPlus`,
    /// 60 s for `DExtra` and `DCS`.
    ///
    /// `ircDDBGateway/Common/DPlusHandler.cpp:58`, `DExtraHandler.cpp:52` and
    /// `DCSHandler.cpp:55`.
    #[must_use]
    pub const fn inactivity_timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::DPlus => 30,
            Self::DExtra | Self::Dcs => 60,
        })
    }

    /// Protocol that a reflector with this name speaks.
    ///
    /// The first three characters decide, in upper or lower case: `REF` is
    /// `DPlus`, `XRF` and `XLX` are `DExtra`, `DCS` is `DCS`. Every other name
    /// gives `None`.
    #[must_use]
    pub fn from_reflector_prefix(name: &str) -> Option<Self> {
        match name.get(..3)?.to_ascii_uppercase().as_str() {
            "REF" => Some(Self::DPlus),
            "XRF" | "XLX" => Some(Self::DExtra),
            "DCS" => Some(Self::Dcs),
            _ => None,
        }
    }
}

forward_formats!(ProtocolKind, name: Display);

impl FromStr for ProtocolKind {
    type Err = TypeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|protocol| protocol.name().eq_ignore_ascii_case(value))
            .ok_or(TypeError::UnknownProtocol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn every_protocol_has_its_port_and_a_name_that_reads_back() -> TestResult {
        for (protocol, name, port) in [
            (ProtocolKind::DPlus, "DPlus", 20001),
            (ProtocolKind::DExtra, "DExtra", 30001),
            (ProtocolKind::Dcs, "DCS", 30051),
        ] {
            assert_eq!(protocol.default_port().get(), port, "port of {name}");
            assert_eq!(protocol.to_string(), name, "name of {protocol:?}");
            for text in [
                name.to_owned(),
                name.to_lowercase(),
                name.to_uppercase(),
                format!("{protocol:?}"),
            ] {
                assert_eq!(text.parse::<ProtocolKind>()?, protocol, "{text}");
            }
        }
        for unknown in ["", "D-Plus", "DPlus ", "REF", "CCS"] {
            assert_eq!(
                unknown.parse::<ProtocolKind>(),
                Err(TypeError::UnknownProtocol),
                "{unknown:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_station_polls_many_times_before_it_gives_up() {
        for (protocol, interval, timeout) in [
            (ProtocolKind::DPlus, 1, 30),
            (ProtocolKind::DExtra, 10, 60),
            (ProtocolKind::Dcs, 5, 60),
        ] {
            assert_eq!(
                protocol.poll_interval().as_secs(),
                interval,
                "seconds between two polls of {protocol}"
            );
            assert_eq!(
                protocol.inactivity_timeout().as_secs(),
                timeout,
                "seconds of silence that end a link of {protocol}"
            );
        }
    }

    #[test]
    fn the_first_three_letters_of_a_reflector_tell_its_protocol() {
        for (name, protocol) in [
            ("REF030", Some(ProtocolKind::DPlus)),
            ("ref030", Some(ProtocolKind::DPlus)),
            ("Ref030", Some(ProtocolKind::DPlus)),
            ("XRF030", Some(ProtocolKind::DExtra)),
            ("XLX307", Some(ProtocolKind::DExtra)),
            ("DCS001", Some(ProtocolKind::Dcs)),
            ("DCS", Some(ProtocolKind::Dcs)),
            ("FOO123", None),
            ("XR", None),
            ("", None),
            ("D\u{c9}CS", None),
        ] {
            assert_eq!(
                ProtocolKind::from_reflector_prefix(name),
                protocol,
                "{name:?}"
            );
        }
    }
}
