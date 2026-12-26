//! The files of `BlueZ`, the Bluetooth program of the panel.
//!
//! Both are a [`ConfigFile`](crate::config_file::ConfigFile):
//!
//! - [`MAIN_CONFIG`] has the settings of the adapter: [`NAME`], [`CLASS`],
//!   [`CONTROLLER_MODE`], [`ALWAYS_PAIRABLE`] and [`DISCOVERABLE_TIMEOUT`].
//!   The panel changes the controller mode.
//! - `/var/lib/bluetooth/<adapter>/<device>/info` has what `BlueZ` knows of a
//!   paired device: [`NAME`], [`CLASS`] and the other settings here. The keys
//!   in it are secret.
//!
//! ```
//! use tmd750_panel::bluetooth::{CLASS, SERVICES};
//! use tmd750_panel::config_file::ConfigFile;
//!
//! let info = ConfigFile::from("[General]\nClass=0x240404\nServices=1108;110b;\n");
//! assert_eq!(info.get(&CLASS)?, Some(0x24_0404));
//! assert_eq!(info.get(&SERVICES)?.unwrap_or_default(), ["1108", "110b"]);
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use crate::config_file::Key;
use crate::value::{hexadecimal, text_enum};

/// The path of the configuration of `BlueZ`.
pub const MAIN_CONFIG: &str = "/etc/bluetooth/main.conf";

text_enum! {
    /// Which kinds of Bluetooth the adapter uses.
    pub enum ControllerMode: "ControllerMode" {
        /// Classic Bluetooth and Bluetooth Low Energy.
        Dual = "dual",
        /// Classic Bluetooth.
        BrEdr = "bredr",
        /// Bluetooth Low Energy.
        Le = "le",
    }
}

/// The name of the adapter or of the device.
pub const NAME: Key<str> = Key::text("General", "Name");
/// The class of device, a hexadecimal number.
pub const CLASS: Key<u32> = Key::new(
    "General",
    "Class",
    |name, text| hexadecimal(name, text.trim_end(), 0..=u32::MAX),
    |class| format!("0x{class:06x}"),
);
/// Which kinds of Bluetooth the adapter uses.
pub const CONTROLLER_MODE: Key<ControllerMode> = Key::new(
    "General",
    "ControllerMode",
    |_name, text| text.trim_end().parse(),
    ControllerMode::to_string,
);
/// Whether devices can pair when no program is there to ask the user.
pub const ALWAYS_PAIRABLE: Key<bool> = Key::boolean("General", "AlwaysPairable");
/// For how many seconds devices can find the adapter; 0 is without end.
pub const DISCOVERABLE_TIMEOUT: Key<u32> = Key::number("General", "DiscoverableTimeout");

/// Whether the device can use services without a question to the user.
pub const TRUSTED: Key<bool> = Key::boolean("General", "Trusted");
/// Whether the adapter refuses the device.
pub const BLOCKED: Key<bool> = Key::boolean("General", "Blocked");
/// The UUIDs of the device's services.
pub const SERVICES: Key<[String]> = list("General", "Services");
/// The kinds of Bluetooth that the device has, such as `BR/EDR` and `LE`.
pub const SUPPORTED_TECHNOLOGIES: Key<[String]> = list("General", "SupportedTechnologies");
/// The type of the device's address, such as `public`.
pub const ADDRESS_TYPE: Key<str> = Key::text("General", "AddressType");
/// The kind of Bluetooth for a new connection, such as `last-used`.
pub const PREFERRED_BEARER: Key<str> = Key::text("General", "PreferredBearer");
/// The kind of Bluetooth of the last connection, such as `bredr`.
pub const LAST_USED_BEARER: Key<str> = Key::text("General", "LastUsedBearer");
/// What a Low Energy device looks like, a hexadecimal number.
pub const APPEARANCE: Key<u16> = Key::new(
    "General",
    "Appearance",
    |name, text| hexadecimal(name, text.trim_end(), 0..=u16::MAX),
    |appearance| format!("0x{appearance:04x}"),
);

/// The link key of a classic device, in hexadecimal digits.
pub const LINK_KEY: Key<str> = Key::text("LinkKey", "Key");
/// The type of the link key.
pub const LINK_KEY_TYPE: Key<u32> = Key::number("LinkKey", "Type");
/// The length of the PIN with which the device was paired.
pub const PIN_LENGTH: Key<u32> = Key::number("LinkKey", "PINLength");
/// The key that belongs to the changing addresses of a Low Energy device, in
/// hexadecimal digits.
pub const IDENTITY_RESOLVING_KEY: Key<str> = Key::text("IdentityResolvingKey", "Key");
/// The long-term key of the section `PeripheralLongTermKey`, in hexadecimal
/// digits.
pub const PERIPHERAL_LONG_TERM_KEY: Key<str> = Key::text("PeripheralLongTermKey", "Key");
/// The long-term key of the section `SlaveLongTermKey`, in hexadecimal digits.
pub const SLAVE_LONG_TERM_KEY: Key<str> = Key::text("SlaveLongTermKey", "Key");

/// A setting that is a list with a `;` after every item.
const fn list(section: &'static str, name: &'static str) -> Key<[String]> {
    Key::new(
        section,
        name,
        |_name, text| {
            let items = text.trim_end().split(';').filter(|item| !item.is_empty());
            Ok(items.map(str::to_owned).collect())
        },
        |items| items.iter().flat_map(|item| [item, ";"]).collect(),
    )
}

#[cfg(test)]
mod tests;
