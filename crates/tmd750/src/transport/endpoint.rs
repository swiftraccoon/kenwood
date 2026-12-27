//! Where a program reaches the radio.

use std::fmt;

use kenwood_transport::bluetooth::{BluetoothAddress, RfcommChannel};

use super::{SerialCandidate, UsbRole};

/// One of the three ways from the radio to a computer. Menus 982 to 986 choose
/// among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Interface {
    /// The USB port of the main unit.
    MainUnitUsb,
    /// The USB port of the operation panel.
    PanelUsb,
    /// Bluetooth, which the operation panel has.
    Bluetooth,
}

impl Interface {
    /// All three, in the order of the menus.
    pub const ALL: [Self; 3] = [Self::MainUnitUsb, Self::PanelUsb, Self::Bluetooth];

    /// The value of Menus 982 to 986 that names it.
    ///
    /// ```
    /// use kenwood_tmd750::Setting;
    /// use kenwood_tmd750::transport::Interface;
    ///
    /// for interface in Interface::ALL {
    ///     let _change = Setting::KissInterface.to(interface.menu_value())?;
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn menu_value(self) -> &'static str {
        match self {
            Self::MainUnitUsb => "USB (Main Unit)",
            Self::PanelUsb => "USB (Panel)",
            Self::Bluetooth => "Bluetooth",
        }
    }
}

/// Writes [`Interface::menu_value`].
impl fmt::Display for Interface {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.menu_value())
    }
}

/// Where a program reaches the radio: a serial port of the computer, or the
/// address of a paired radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A serial port. Both USB ports of the radio are serial ports. So is its
    /// Bluetooth on Windows, which gives a paired radio a COM port.
    Serial(SerialCandidate),
    /// A paired radio, on macOS and Linux.
    Bluetooth {
        /// Its address.
        address: BluetoothAddress,
        /// The RFCOMM channel of its serial port. With `None`, the radio is asked
        /// for it each time.
        channel: Option<RfcommChannel>,
    },
}

impl Endpoint {
    /// The path of the port or the address, for messages.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Serial(port) => &port.path,
            Self::Bluetooth { address, .. } => address.as_str(),
        }
    }

    /// The serial port, if it is one.
    #[must_use]
    pub const fn serial(&self) -> Option<&SerialCandidate> {
        match self {
            Self::Serial(port) => Some(port),
            Self::Bluetooth { .. } => None,
        }
    }

    /// The interface of the radio that is reached here, as
    /// [`SerialCandidate::interface`] tells for a serial port.
    #[must_use]
    pub const fn interface(&self) -> Option<Interface> {
        match self {
            Self::Serial(port) => port.interface(),
            Self::Bluetooth { .. } => Some(Interface::Bluetooth),
        }
    }

    /// Whether the radio is reached over Bluetooth here.
    #[must_use]
    pub const fn uses_bluetooth(&self) -> bool {
        matches!(self.interface(), Some(Interface::Bluetooth))
    }
}

/// Writes [`Endpoint::name`].
impl fmt::Display for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl From<SerialCandidate> for Endpoint {
    fn from(port: SerialCandidate) -> Self {
        Self::Serial(port)
    }
}

impl SerialCandidate {
    /// The interface of a TM-D750 at this port, by its USB ids. `None` for another
    /// device on USB, and for the drive of a TM-D750.
    ///
    /// A port that is not on USB counts as [`Interface::Bluetooth`], because the
    /// radio has no other connection to a computer. Whether the port is one of a
    /// radio at all, only [`Radio::identify`](crate::Radio::identify) can tell.
    #[must_use]
    pub const fn interface(&self) -> Option<Interface> {
        match (self.usb_role(), self.vid) {
            (Some(UsbRole::MainUnit), _) => Some(Interface::MainUnitUsb),
            (Some(UsbRole::OperationPanel), _) => Some(Interface::PanelUsb),
            (None, None) => Some(Interface::Bluetooth),
            (Some(UsbRole::MassStorage), _) | (None, Some(_)) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{KENWOOD_VID, TMD750_MAIN_PID, TMD750_MSC_PID, TMD750_PANEL_PID};

    fn port(path: &str, ids: Option<(u16, u16)>) -> SerialCandidate {
        SerialCandidate {
            path: path.to_owned(),
            vid: ids.map(|(vid, _)| vid),
            pid: ids.map(|(_, pid)| pid),
        }
    }

    #[test]
    fn the_usb_ids_tell_the_interface_of_a_port() {
        for (ids, interface) in [
            (
                Some((KENWOOD_VID, TMD750_MAIN_PID)),
                Some(Interface::MainUnitUsb),
            ),
            (
                Some((KENWOOD_VID, TMD750_PANEL_PID)),
                Some(Interface::PanelUsb),
            ),
            (Some((KENWOOD_VID, TMD750_MSC_PID)), None),
            (Some((0x1234, TMD750_PANEL_PID)), None),
            (None, Some(Interface::Bluetooth)),
        ] {
            let endpoint = Endpoint::from(port("COM5", ids));
            assert_eq!(endpoint.interface(), interface, "{ids:?}");
            assert_eq!(
                endpoint.uses_bluetooth(),
                interface == Some(Interface::Bluetooth),
                "{ids:?}"
            );
            assert_eq!(endpoint.to_string(), "COM5", "{ids:?}");
        }
    }

    #[test]
    fn a_paired_radio_is_named_by_its_address() -> Result<(), Box<dyn std::error::Error>> {
        let endpoint = Endpoint::Bluetooth {
            address: "00:11:22:aa:bb:cc".parse()?,
            channel: None,
        };
        assert_eq!(endpoint.to_string(), "00-11-22-AA-BB-CC");
        assert_eq!(endpoint.interface(), Some(Interface::Bluetooth));
        assert_eq!(endpoint.serial(), None);
        Ok(())
    }
}
