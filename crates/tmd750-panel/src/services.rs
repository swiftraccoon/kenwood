//! The services of the panel and their configuration files.
//!
//! `systemd` starts the services that have a [`Unit`]; the firmware starts
//! those for D-STAR without one. The binary form of an [`Inventory`] belongs to
//! this crate; no program of the panel reads it.
//!
//! ```
//! use tmd750_panel::services::{Inventory, ServiceKind};
//!
//! let changed = "/etc/avahi/avahi-daemon.conf".parse()?;
//! let services = Inventory::panel().readers([&changed]);
//! assert_eq!(services, [ServiceKind::Avahi].into());
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use std::collections::{BTreeMap, BTreeSet};

use crate::Error;
use crate::backup::AbsolutePath;
use crate::binary::{Binary, decode, encode, read_choice, write_choice};
use crate::value::{checked_text, text_enum};
use crate::{bluetooth, dstar_gateway, dstar_hosts, wlan};

/// The place for a unit of `Dropbear`.
///
/// The firmware has none, so its SSH server does not start by itself. A unit
/// that is only on the [`overlay`](crate::overlay) does not start with the
/// system either: something has to start it once the overlay is there.
pub const DROPBEAR_UNIT: &str = "/etc/systemd/system/dropbear.service";
/// The place for the public keys with which users can log in over SSH. The
/// firmware has none.
pub const DROPBEAR_AUTHORIZED_KEYS: &str = "/etc/dropbear/authorized_keys";
/// The configuration of `Avahi`.
pub const AVAHI_CONFIG: &str = "/etc/avahi/avahi-daemon.conf";
/// The configuration of `systemd-timesyncd`.
pub const TIMESYNCD_CONFIG: &str = "/etc/systemd/timesyncd.conf";
/// The configuration of `ntpd`.
pub const NTP_CONFIG: &str = "/etc/ntp.conf";
/// The package sources of `apt`.
pub const APT_SOURCES: &str = "/etc/apt/sources.list";
/// The configuration of `apt`.
pub const APT_CONFIG: &str = "/etc/apt/apt.conf";
/// The configuration of the DNS resolver, a symbolic link.
pub const RESOLVER_CONFIG: &str = "/etc/resolv.conf";
/// The symbolic link for the DNS resolver in a new radio.
pub const FACTORY_RESOLVER_CONFIG: &str = "/etc/resolv-conf.systemd";
/// The configuration of `hostapd`.
pub const HOSTAPD_CONFIG: &str = "/etc/hostapd.conf";

text_enum! {
    /// A service of the panel.
    pub enum ServiceKind: "service" {
        /// The SSH server `Dropbear`. Firmware 1.02 has the program without a
        /// unit; firmware 1.03 does not have it.
        Dropbear = "dropbear",
        /// The mDNS server `Avahi`.
        Avahi = "avahi",
        /// The time client `systemd-timesyncd`.
        Timesyncd = "timesyncd",
        /// The time client and server `ntpd`.
        Ntp = "ntp",
        /// The package manager `apt`.
        Apt = "apt",
        /// The D-STAR gateway `ircddbgatewayd`.
        DstarGateway = "dstar-gateway",
        /// The time server `timeserverd` for D-STAR.
        DstarTimeServer = "dstar-timeserver",
        /// The APRS transmitter `aprstransmitd` for D-STAR.
        DstarAprsTransmit = "dstar-aprs-transmit",
        /// The remote control `remotecontrold` of the D-STAR gateway.
        DstarRemoteControl = "dstar-remote-control",
        /// The `StarNet` server `starnetserverd` for D-STAR.
        DstarStarNetServer = "dstar-starnet-server",
        /// The text transmitter `texttransmitd` for D-STAR.
        DstarTextTransmit = "dstar-text-transmit",
        /// The timer `timercontrold` of the D-STAR gateway.
        DstarTimerControl = "dstar-timer-control",
        /// The voice transmitter `voicetransmitd` for D-STAR.
        DstarVoiceTransmit = "dstar-voice-transmit",
    }
}

impl ServiceKind {
    /// The service as the panel has it.
    #[must_use]
    pub fn service(self) -> Service {
        let enabled = |name: &str| Some((name.to_owned(), true));
        let (unit, executable) = match self {
            Self::Dropbear => (None, "/usr/sbin/dropbear"),
            Self::Avahi => (enabled("avahi-daemon.service"), "/usr/sbin/avahi-daemon"),
            Self::Timesyncd => (
                enabled("systemd-timesyncd.service"),
                "/usr/lib/systemd/systemd-timesyncd",
            ),
            Self::Ntp => (Some(("ntpd.service".to_owned(), false)), "/usr/sbin/ntpd"),
            Self::Apt => (None, "/usr/bin/apt"),
            Self::DstarGateway => (None, "/usr/bin/ircddbgatewayd"),
            Self::DstarTimeServer => (None, "/usr/bin/timeserverd"),
            Self::DstarAprsTransmit => (None, "/usr/bin/aprstransmitd"),
            Self::DstarRemoteControl => (None, "/usr/bin/remotecontrold"),
            Self::DstarStarNetServer => (None, "/usr/bin/starnetserverd"),
            Self::DstarTextTransmit => (None, "/usr/bin/texttransmitd"),
            Self::DstarTimerControl => (None, "/usr/bin/timercontrold"),
            Self::DstarVoiceTransmit => (None, "/usr/bin/voicetransmitd"),
        };
        Service {
            unit: unit.map(|(name, enabled)| Unit {
                name: UnitName(name),
                enabled: Some(enabled),
            }),
            executable: AbsolutePath::known(executable),
            config_paths: self.config_paths(),
        }
    }

    /// The configuration files that the service of the panel reads.
    fn config_paths(self) -> BTreeSet<AbsolutePath> {
        let files: &[&str] = match self {
            Self::Dropbear => &[DROPBEAR_UNIT, DROPBEAR_AUTHORIZED_KEYS],
            Self::Avahi => &[AVAHI_CONFIG],
            Self::Timesyncd => &[TIMESYNCD_CONFIG],
            Self::Ntp => &[NTP_CONFIG],
            Self::Apt => &[APT_SOURCES, APT_CONFIG],
            Self::DstarGateway => &[dstar_gateway::CONFIG, dstar_gateway::DEFAULT_CONFIG],
            Self::DstarTimeServer
            | Self::DstarAprsTransmit
            | Self::DstarRemoteControl
            | Self::DstarStarNetServer
            | Self::DstarTextTransmit
            | Self::DstarTimerControl
            | Self::DstarVoiceTransmit => &[dstar_gateway::CONFIG],
        };
        let mut paths = known_paths(files);
        if matches!(
            self,
            Self::DstarGateway | Self::DstarTimeServer | Self::DstarStarNetServer
        ) {
            paths.extend(dstar_hosts::paths().map(AbsolutePath::known));
        }
        paths
    }
}

impl Binary for ServiceKind {
    fn write(&self, data: &mut Vec<u8>) {
        write_choice(self, Self::ALL, data);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        read_choice("service", Self::ALL, data)
    }
}

checked_text! {
    /// The name of a service unit of `systemd`.
    pub struct UnitName:
        "unit",
        "a name of letters, digits and @._:- that ends with .service",
        |name| {
            let known = |byte: u8| byte.is_ascii_alphanumeric() || b"@._:-".contains(&byte);
            name.ends_with(".service") && name.bytes().all(known)
        };
}

/// How `systemd` starts a service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// The name of the unit.
    pub name: UnitName,
    /// Whether the service starts with the system; `None` when this is not
    /// known.
    pub enabled: Option<bool>,
}

/// The values of the byte for [`Unit::enabled`].
const ENABLED: [Option<bool>; 3] = [None, Some(false), Some(true)];

/// A program and the files that it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The unit, when `systemd` starts the program.
    pub unit: Option<Unit>,
    /// The path of the program.
    pub executable: AbsolutePath,
    /// The configuration files.
    pub config_paths: BTreeSet<AbsolutePath>,
}

impl Binary for Service {
    fn write(&self, data: &mut Vec<u8>) {
        write_choice(&self.unit.is_some(), &[false, true], data);
        if let Some(unit) = &self.unit {
            unit.name.0.write(data);
        }
        self.executable.write(data);
        self.config_paths.write(data);
        let enabled = self.unit.as_ref().and_then(|unit| unit.enabled);
        write_choice(&enabled, &ENABLED, data);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        let name = if read_choice("unit flag", &[false, true], data)? {
            Some(String::read(data)?.parse()?)
        } else {
            None
        };
        let executable = Binary::read(data)?;
        let config_paths = Binary::read(data)?;
        let enabled = read_choice("enabled flag", &ENABLED, data)?;
        if name.is_none() && enabled.is_some() {
            return Err(Error::Missing { field: "unit" });
        }
        Ok(Self {
            unit: name.map(|name| Unit { name, enabled }),
            executable,
            config_paths,
        })
    }
}

/// The services of a panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Inventory {
    /// The services by their kinds.
    pub services: BTreeMap<ServiceKind, Service>,
}

impl Inventory {
    const FORMAT: &str = "TMD750HS";

    /// Every service as the panel has it.
    #[must_use]
    pub fn panel() -> Self {
        let kinds = ServiceKind::ALL.iter();
        Self {
            services: kinds.map(|kind| (*kind, kind.service())).collect(),
        }
    }

    /// The services that read one of the files. They have to start again after
    /// a change of it.
    #[must_use]
    pub fn readers<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a AbsolutePath>,
    ) -> BTreeSet<ServiceKind> {
        let paths: BTreeSet<_> = paths.into_iter().collect();
        let reads =
            |service: &Service| service.config_paths.iter().any(|path| paths.contains(path));
        let services = self.services.iter();
        services
            .filter(|(_kind, service)| reads(service))
            .map(|(kind, _service)| *kind)
            .collect()
    }

    /// Reads the binary form of an inventory.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongFormat`], [`Error::Truncated`] or
    /// [`Error::TrailingBytes`] when the data is not one inventory,
    /// [`Error::Duplicate`] when it has a service or a path of a service twice,
    /// [`Error::Missing`] when a service without a unit is enabled or
    /// disabled, and [`Error::InvalidValue`], [`Error::OutOfRange`] or
    /// [`Error::InvalidEncoding`] for a wrong version, name, path or number.
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        decode(Self::FORMAT, data).map(|services| Self { services })
    }

    /// Writes the binary form of the inventory.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(Self::FORMAT, &self.services)
    }
}

/// The configuration files of the services, of WLAN and Bluetooth, of the DNS
/// resolver and of `hostapd`. They are the files for a
/// [`Backup`](crate::backup::Backup); it can have others, too.
///
/// [`wlan::SUPPLICANT_CONFIG`] is not among them, because the panel makes it
/// anew each time.
#[must_use]
pub fn config_paths() -> BTreeSet<AbsolutePath> {
    let kinds = ServiceKind::ALL.iter();
    let mut paths: BTreeSet<_> = kinds.flat_map(|kind| kind.config_paths()).collect();
    paths.extend(known_paths(&[
        wlan::NETWORK_CONFIG,
        bluetooth::MAIN_CONFIG,
        RESOLVER_CONFIG,
        FACTORY_RESOLVER_CONFIG,
        HOSTAPD_CONFIG,
    ]));
    paths
}

fn known_paths(paths: &[&str]) -> BTreeSet<AbsolutePath> {
    paths.iter().copied().map(AbsolutePath::known).collect()
}

#[cfg(test)]
mod tests;
