//! The USB functions of the panel and the scripts that switch them.
//!
//! The panel has one USB gadget of Linux' `libcomposite` with one
//! configuration. A [`Script`] adds one function to it and writes the
//! [attributes](Script::attributes) of the whole gadget, so a gadget with both
//! functions has the product ID of the script that ran last. The rules in
//! [`UDEV_RULES`] start and stop both scripts. Menu 980 of the radio is a
//! [`Selection`] of one function.

use std::fmt;
use std::str::FromStr;

use crate::Error;
use crate::command_line::exactly;
use crate::value::text_enum;

/// The directory of the gadget.
pub const GADGET: &str = "/sys/kernel/config/usb_gadget/g1";
/// The directory of its configuration.
pub const CONFIGURATION: &str = "/sys/kernel/config/usb_gadget/g1/configs/c.1";
/// The attribute that takes the name of a USB device controller and binds the
/// gadget to it.
pub const CONTROLLER: &str = "/sys/kernel/config/usb_gadget/g1/UDC";
/// The rules with which `udev` starts and stops the scripts.
pub const UDEV_RULES: &str = "/etc/udev/rules.d/97-ustotg.rules";
/// The partition that the mass storage shows to the computer.
pub const STORAGE_DEVICE: &str = "/dev/mmcblk0p1";
/// Where the panel mounts that partition.
pub const STORAGE_MOUNT_POINT: &str = "/sdHd/1";
/// The vendor ID of the gadget.
pub const VENDOR_ID: u16 = 0x2166;

text_enum! {
    /// A script that gives the gadget one function.
    pub enum Script: "script" {
        /// The serial port (CDC ACM).
        Serial = "/sbin/stm32_usbotg_cdc_config.sh",
        /// The mass storage.
        MassStorage = "/sbin/stm32_usbotg_msc_config.sh",
    }
}

/// A file of the gadget and what a script writes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// The path of the file.
    pub path: String,
    /// The text, without a line ending.
    pub value: String,
}

impl Script {
    /// The product ID that the script gives the gadget.
    #[must_use]
    pub const fn product_id(self) -> u16 {
        match self {
            Self::Serial => 0x9032,
            Self::MassStorage => 0x9033,
        }
    }

    /// The directory that the script makes for its function.
    ///
    /// ```
    /// use tmd750_panel::usb_gadget::Script;
    ///
    /// assert_eq!(
    ///     Script::Serial.function(),
    ///     "/sys/kernel/config/usb_gadget/g1/functions/acm.0"
    /// );
    /// ```
    #[must_use]
    pub fn function(self) -> String {
        format!("{GADGET}/functions/{}", self.function_name())
    }

    /// The symbolic link that puts the function into the configuration.
    #[must_use]
    pub fn link(self) -> String {
        format!("{CONFIGURATION}/{}", self.function_name())
    }

    /// What the script writes, in this order. At the end it binds the gadget
    /// to a [`CONTROLLER`].
    #[must_use]
    pub fn attributes(self) -> Vec<Attribute> {
        let strings = format!("{GADGET}/strings/0x409");
        let mut attributes = vec![
            (format!("{GADGET}/bDeviceClass"), "0x00".to_owned()),
            (format!("{GADGET}/bDeviceSubClass"), "0x00".to_owned()),
            (format!("{GADGET}/bDeviceProtocol"), "0x00".to_owned()),
            (format!("{GADGET}/bMaxPacketSize0"), "0x40".to_owned()),
            (format!("{GADGET}/idVendor"), format!("{VENDOR_ID:#06x}")),
            (
                format!("{GADGET}/idProduct"),
                format!("{:#06x}", self.product_id()),
            ),
            (format!("{GADGET}/bcdDevice"), "0x0100".to_owned()),
            (format!("{strings}/serialnumber"), "0x00".to_owned()),
            (format!("{strings}/manufacturer"), "JVCKENWOOD".to_owned()),
            (format!("{strings}/product"), "TM-D750".to_owned()),
            (
                format!("{CONFIGURATION}/strings/0x409/configuration"),
                "Config 1: ACM".to_owned(),
            ),
            (format!("{CONFIGURATION}/MaxPower"), "500".to_owned()),
        ];
        if self == Self::MassStorage {
            let path = format!("{}/lun.0/file", self.function());
            attributes.push((path, STORAGE_DEVICE.to_owned()));
        }
        attributes
            .into_iter()
            .map(|(path, value)| Attribute { path, value })
            .collect()
    }

    const fn function_name(self) -> &'static str {
        match self {
            Self::Serial => "acm.0",
            Self::MassStorage => "mass_storage.0",
        }
    }
}

text_enum! {
    /// What a script does with its function.
    pub enum Action: "action" {
        /// Adds it to the gadget.
        Start = "start",
        /// Removes it from the gadget.
        Stop = "stop",
        /// Removes it and adds it again.
        Restart = "restart",
    }
}

/// One call of a script.
///
/// `Display` writes the path of the script and the action. `FromStr` reads
/// them; it fails with [`Error::ArgumentCount`] and [`Error::InvalidValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Command {
    /// The script.
    pub script: Script,
    /// The argument.
    pub action: Action,
}

impl fmt::Display for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.script, self.action)
    }
}

impl FromStr for Command {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (script, arguments) = words.split_first().unwrap_or((&"", &[]));
        let script: Script = script.parse()?;
        let [action] = exactly(script.as_str(), arguments)?;
        Ok(Self {
            script,
            action: action.parse()?,
        })
    }
}

text_enum! {
    /// The USB function that Menu 980 of the radio selects.
    pub enum Selection: "USB function" {
        /// The menu shows "Off".
        Off = "OFF",
        /// The menu shows "COM+AF In/Out".
        SerialAndAudio = "CDCAUDIO",
        /// The menu shows "Mass Storage".
        MassStorage = "MSC",
    }
}

impl Selection {
    /// The calls that switch the gadget to the selection: they stop what is
    /// not selected before they start what is.
    ///
    /// ```
    /// use tmd750_panel::usb_gadget::Selection;
    ///
    /// let lines = Selection::MassStorage.commands().map(|command| command.to_string());
    /// assert_eq!(
    ///     lines,
    ///     [
    ///         "/sbin/stm32_usbotg_cdc_config.sh stop",
    ///         "/sbin/stm32_usbotg_msc_config.sh start",
    ///     ]
    /// );
    /// ```
    #[must_use]
    pub const fn commands(self) -> [Command; 2] {
        const fn call(script: Script, action: Action) -> Command {
            Command { script, action }
        }
        match self {
            Self::Off => [
                call(Script::MassStorage, Action::Stop),
                call(Script::Serial, Action::Stop),
            ],
            Self::SerialAndAudio => [
                call(Script::MassStorage, Action::Stop),
                call(Script::Serial, Action::Start),
            ],
            Self::MassStorage => [
                call(Script::Serial, Action::Stop),
                call(Script::MassStorage, Action::Start),
            ],
        }
    }
}

#[cfg(test)]
mod tests;
