//! The WLAN configuration: `wpa_supplicant` and `systemd-networkd`.
//!
//! [`SUPPLICANT_CONFIG`] is a [`SupplicantConfig`]: settings such as
//! [`CONTROL_INTERFACE`] and a block with settings such as [`SSID`] for every
//! network. [`NETWORK_CONFIG`] is a [`ConfigFile`] with the settings
//! [`INTERFACE`] and [`DHCP`].
//!
//! When WLAN is turned on, `ex5240-Head_main` restarts
//! `systemd-networkd.service` and [`SUPPLICANT_UNIT`]. Then it starts
//! `wpa_supplicant` itself, unless that runs. It does not write the block of a
//! [`network`]: it gives every setting to `wpa_supplicant` as an argument of
//! the program `wpa_cli`, in quotes as [`shell_quote`] writes them.

use std::fmt;
use std::str::FromStr;

use crate::Error;
use crate::config_file::{ConfigFile, Key};

/// The path of the configuration of `wpa_supplicant`.
///
/// The panel writes [`INITIAL_SUPPLICANT_CONFIG`] to it before it starts the
/// program, and `wpa_supplicant` can add the networks with their passwords.
/// `/tmp` is in memory, so the file does not outlast the running system. The
/// root file system also has `/etc/wpa_supplicant.conf`, which the panel does
/// not use.
pub const SUPPLICANT_CONFIG: &str = "/tmp/wpa_supplicant.conf";
/// The path of the configuration of `systemd-networkd`.
///
/// The panel writes [`INITIAL_NETWORK_CONFIG`] to it each time it starts. For
/// static IP settings firmware 1.03 leaves only the line `[Match]` and sets the
/// addresses with the program `ip`.
pub const NETWORK_CONFIG: &str = "/etc/WLAN/lib/systemd/network/51-wireless.network";
/// The unit of `systemd` that belongs to `wpa_supplicant`.
///
/// The panel enables it, unless it is enabled, and restarts it each time WLAN
/// is turned on and each time its IP settings change. With firmware 1.02 and
/// 1.03 the unit fails: it names the configuration
/// `/etc/wpa_supplicant/wpa_supplicant-wlan0.conf`, which the root file system
/// does not have.
///
/// `systemd` does not load the unit before the panel restarts it. So a drop-in
/// for it on the [`overlay`](crate::overlay) counts, although the overlay is
/// not there when `systemd` starts.
pub const SUPPLICANT_UNIT: &str = "wpa_supplicant@wlan0.service";

/// The first text of [`SUPPLICANT_CONFIG`], which has no network.
pub const INITIAL_SUPPLICANT_CONFIG: &str = "\
ctrl_interface=/var/run/wpa_supplicant
ctrl_interface_group=0
update_config=1
";
/// The first text of [`NETWORK_CONFIG`].
pub const INITIAL_NETWORK_CONFIG: &str = "\
[Match]
Name=wlan0
[Network]
DHCP=ipv4
";

/// The directory of the sockets for `wpa_cli`.
pub const CONTROL_INTERFACE: Key<str> = Key::text("", "ctrl_interface");
/// The group that can use the sockets.
pub const CONTROL_INTERFACE_GROUP: Key<str> = Key::text("", "ctrl_interface_group");
/// Whether `wpa_supplicant` can change its configuration.
pub const UPDATE_CONFIG: Key<bool> = Key::flag("", "update_config");

/// The name of a network.
pub const SSID: Key<str> = Key::new("", "ssid", read_string, quote);
/// The password for WPA2, or its key in 64 hexadecimal digits.
pub const PSK: Key<str> = Key::new("", "psk", read_psk, write_psk);
/// The password for WPA3.
pub const SAE_PASSWORD: Key<str> = Key::new("", "sae_password", read_string, quote);
/// The protocols of a network, such as `WPA2`.
pub const PROTOCOLS: Key<str> = Key::text("", "proto");
/// The ways to get a key, such as `WPA-PSK SAE`.
pub const KEY_MANAGEMENT: Key<str> = Key::text("", "key_mgmt");
/// The ciphers for the data, such as `CCMP`.
pub const PAIRWISE_CIPHERS: Key<str> = Key::text("", "pairwise");
/// Whether management frames are protected: 0 no, 1 if possible, 2 always.
pub const FRAME_PROTECTION: Key<u32> = Key::number("", "ieee80211w");
/// Whether to ask for a network by its name, which also finds a hidden one.
pub const SCAN_SSID: Key<bool> = Key::flag("", "scan_ssid");

/// The network interface that the settings are for.
pub const INTERFACE: Key<str> = Key::text("Match", "Name");
/// The kinds of address that the interface gets with DHCP, such as `ipv4`.
pub const DHCP: Key<str> = Key::text("Network", "DHCP");

/// How a network is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Security {
    /// WPA2 with a password.
    Wpa2,
    /// WPA2 or WPA3 with the same password.
    Wpa2OrWpa3,
    /// WPA3 with a password.
    Wpa3,
    /// No protection.
    Open,
}

/// Takes the number that the radio stores with a network: 0, 1 and 2 in the
/// order of the variants, any other number for an open network.
impl From<u8> for Security {
    fn from(number: u8) -> Self {
        match number {
            0 => Self::Wpa2,
            1 => Self::Wpa2OrWpa3,
            2 => Self::Wpa3,
            _ => Self::Open,
        }
    }
}

/// The settings that the panel gives `wpa_supplicant` for a network.
///
/// The radio stores the name of a network in Shift-JIS; the panel converts it
/// to UTF-8 before. An open network has the setting [`PSK`], too.
///
/// ```
/// use tmd750_panel::wlan::{Security, network};
///
/// let network = network("Cafe", "secret", Security::Wpa3)?;
/// assert_eq!(
///     network.to_string(),
///     "\
/// ssid=\"Cafe\"
/// sae_password=\"secret\"
/// proto=RSN
/// key_mgmt=SAE
/// pairwise=CCMP
/// ieee80211w=2
/// scan_ssid=1
/// "
/// );
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
///
/// # Errors
///
/// Returns [`Error::InvalidSecret`] when the name or the password has a line
/// break.
pub fn network(ssid: &str, password: &str, security: Security) -> Result<ConfigFile, Error> {
    let mut network = ConfigFile::new();
    network.set(&SSID, ssid)?;
    if security != Security::Wpa3 {
        network.set(&PSK, password)?;
    }
    if matches!(security, Security::Wpa2OrWpa3 | Security::Wpa3) {
        network.set(&SAE_PASSWORD, password)?;
    }
    let (protocols, key_management, frame_protection) = match security {
        Security::Wpa2 => (Some("WPA2"), "WPA-PSK", Some(0)),
        Security::Wpa2OrWpa3 => (Some("RSN"), "WPA-PSK SAE", Some(2)),
        Security::Wpa3 => (Some("RSN"), "SAE", Some(2)),
        Security::Open => (None, "NONE", None),
    };
    if let Some(protocols) = protocols {
        network.set(&PROTOCOLS, protocols)?;
    }
    network.set(&KEY_MANAGEMENT, key_management)?;
    network.set(&PAIRWISE_CIPHERS, "CCMP")?;
    if let Some(frame_protection) = frame_protection {
        network.set(&FRAME_PROTECTION, &frame_protection)?;
    }
    network.set(&SCAN_SSID, &true)?;
    Ok(network)
}

/// The configuration of `wpa_supplicant`.
///
/// `FromStr` reads the file and `Display` writes it: first the settings, then
/// the blocks of the networks, each after a blank line. Reading drops the other
/// blank lines and the white space around a line. It fails with [`Error::Line`]
/// when a block has no end.
///
/// ```
/// use tmd750_panel::wlan::{INITIAL_SUPPLICANT_CONFIG, Security, SupplicantConfig, network};
///
/// let mut config: SupplicantConfig = INITIAL_SUPPLICANT_CONFIG.parse()?;
/// config.networks = vec![network("Cafe", "secret", Security::Wpa2)?];
/// assert_eq!(config.to_string().parse(), Ok(config));
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SupplicantConfig {
    /// The settings outside the blocks.
    pub settings: ConfigFile,
    /// The settings of every network.
    pub networks: Vec<ConfigFile>,
}

impl fmt::Display for SupplicantConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.settings.to_string();
        for line in settings.lines() {
            writeln!(formatter, "{line}")?;
        }
        for (position, network) in self.networks.iter().enumerate() {
            if position > 0 || !settings.is_empty() {
                writeln!(formatter)?;
            }
            writeln!(formatter, "network={{")?;
            for line in network.to_string().lines() {
                writeln!(formatter, "        {line}")?;
            }
            writeln!(formatter, "}}")?;
        }
        Ok(())
    }
}

impl FromStr for SupplicantConfig {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let mut settings = String::new();
        let mut networks = Vec::new();
        // The number of its first line and the lines of the open block.
        let mut block: Option<(usize, String)> = None;
        for (number, line) in (1..).zip(text.lines().map(str::trim)) {
            match (line, &mut block) {
                ("", _) => {}
                ("network={", None) => block = Some((number, String::new())),
                ("}", Some((_number, lines))) => {
                    networks.push(ConfigFile::from(lines.as_str()));
                    block = None;
                }
                (_, block) => {
                    let block = block.as_mut();
                    let lines = block.map_or(&mut settings, |(_number, lines)| lines);
                    lines.push_str(line);
                    lines.push('\n');
                }
            }
        }
        if let Some((number, _lines)) = block {
            let field = "the end of the block";
            return Err(Error::Line {
                number,
                error: Box::new(Error::Missing { field }),
            });
        }
        Ok(Self {
            settings: ConfigFile::from(settings.as_str()),
            networks,
        })
    }
}

/// Puts a text into single quotes for a shell.
///
/// ```
/// use tmd750_panel::wlan::shell_quote;
///
/// assert_eq!(shell_quote("it's"), r"'it'\''s'");
/// ```
#[must_use]
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Writes a string of `wpa_supplicant`, which has no escapes.
fn quote(text: &str) -> String {
    format!("\"{text}\"")
}

/// The text between the first and the last character when both are quotes.
fn quoted(text: &str) -> Option<&str> {
    text.trim_end().strip_circumfix('"', '"')
}

/// Reads a string in one of the two forms in which `wpa_supplicant` writes it.
fn read_string(name: &'static str, text: &str) -> Result<String, Error> {
    let string = quoted(text).map(str::to_owned);
    string
        .or_else(|| String::from_utf8(hexadecimal_bytes(text.trim_end())?).ok())
        .ok_or(Error::InvalidSecret {
            field: name,
            expected: "a text in quotes or its UTF-8 bytes in hexadecimal digits",
        })
}

fn hexadecimal_bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.chars().map(|digit| digit.to_digit(16));
    let digits: Vec<u32> = digits.collect::<Option<_>>()?;
    let (bytes, rest) = digits.as_chunks::<2>();
    let bytes = bytes
        .iter()
        .map(|[high, low]| u8::try_from(high * 16 + low).ok());
    if rest.is_empty() {
        bytes.collect()
    } else {
        None
    }
}

/// Whether a value of [`PSK`] is a key and not a password.
fn is_key(psk: &str) -> bool {
    psk.len() == 64 && psk.bytes().all(|digit| digit.is_ascii_hexdigit())
}

fn read_psk(name: &'static str, text: &str) -> Result<String, Error> {
    Some(text.trim_end())
        .filter(|text| is_key(text))
        .or_else(|| quoted(text))
        .map(str::to_owned)
        .ok_or(Error::InvalidSecret {
            field: name,
            expected: "a text in quotes or a key of 64 hexadecimal digits",
        })
}

fn write_psk(psk: &str) -> String {
    if is_key(psk) {
        psk.to_owned()
    } else {
        quote(psk)
    }
}

#[cfg(test)]
mod tests;
