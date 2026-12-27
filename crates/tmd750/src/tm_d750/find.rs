//! Finding the radio among the ports of the computer and its paired devices.

#[cfg(any(all(feature = "bluetooth", target_os = "macos"), test))]
use std::fmt;

#[cfg(feature = "bluetooth")]
use kenwood_transport::bluetooth::BluetoothAddress;

use super::{FindError, TmD750};
use crate::radio::readiness::{ControlHost, SystemControlHost};
#[cfg(feature = "bluetooth")]
use crate::transport::Endpoint;
#[cfg(any(all(feature = "bluetooth", target_os = "macos"), test))]
use crate::transport::bluetooth::{BluetoothSelectionError, select_paired_device};
use crate::transport::reenumeration::OtherRadios;
use crate::transport::{Interface, SerialCandidate, UsbRole, named_port};

impl TmD750 {
    /// Find the radio among the computer's USB ports. Nothing is opened yet.
    ///
    /// Both the main unit and the operation panel have a USB port. When both are
    /// connected it takes the main unit's, which needs no wait before
    /// programming mode.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NoRadio`] when there is none, and
    /// [`FindError::Several`] when there is more than one radio to choose from;
    /// then name the port with [`Self::at`].
    pub fn find() -> Result<Self, FindError> {
        Self::find_with(SystemControlHost::new())
    }

    /// Find the radio by the USB port of its main unit, or by the one of its
    /// operation panel. Nothing is opened yet.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::transport::UsbRole;
    ///
    /// let radio = TmD750::find_port(UsbRole::OperationPanel)?;
    /// println!("The panel is at {}", radio.endpoint());
    /// # Ok::<(), kenwood_tmd750::tm_d750::FindError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NoPort`] when no TM-D750 is connected that way, which
    /// is always so for [`UsbRole::MassStorage`], and [`FindError::Several`] when
    /// several are.
    pub fn find_port(role: UsbRole) -> Result<Self, FindError> {
        Self::find_port_with(SystemControlHost::new(), role)
    }

    /// The radio at `port`, such as `/dev/cu.usbmodem101` or `COM5`, or at the port
    /// to which the symbolic link `port` points, such as one in
    /// `/dev/serial/by-id`. Nothing is opened yet.
    ///
    /// On Windows this is also the way over Bluetooth, and needs no feature. A
    /// paired radio has a COM port there, or several of which one works. The
    /// Bluetooth settings of Windows list them; take the outgoing one. On macOS,
    /// use `TmD750::bluetooth`: the port that macOS itself lists for a paired
    /// radio, such as `/dev/cu.TM-D750`, was silent at times.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NotTmD750`] when there is no such port, or when it is
    /// the port of another device on USB.
    pub fn at(port: &str) -> Result<Self, FindError> {
        Self::at_with(SystemControlHost::new(), port)
    }

    /// Find the radio among the devices that are paired with this computer, by the
    /// [name](crate::transport::bluetooth::BLUETOOTH_NAMES) that it has for them.
    /// Nothing is sent to it yet, and it need not be switched on.
    ///
    /// To pair the radio, turn Bluetooth on in its Menu 930, open its Menu 934
    /// (Pairing Mode), and add the device in the settings of the computer within a
    /// minute. Both show the same number: confirm it on the computer, and then with
    /// OK on the radio.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::bluetooth().await?;
    /// println!("{}", radio.read_status().await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// macOS can take more than 20 seconds to list the devices, and can ask you
    /// first whether the program may use Bluetooth. The other systems do not tell a
    /// program which devices are paired:
    ///
    /// - On Linux, `bluetoothctl devices Paired` lists them. Use
    ///   [`Self::bluetooth_at`] with the address of the radio.
    /// - On Windows, use [`Self::at`] with the COM port of the radio.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NotPaired`] when no paired device has such a name,
    /// [`FindError::SeveralPaired`] when several have, [`FindError::NoPairedList`]
    /// on Linux, and [`FindError::NoBluetooth`] on Windows.
    #[cfg(feature = "bluetooth")]
    pub async fn bluetooth() -> Result<Self, FindError> {
        Self::bluetooth_at(paired_radio().await?)
    }

    /// The paired radio with this address, on macOS and Linux. Nothing is opened
    /// yet.
    ///
    /// Use it when [`Self::bluetooth`] finds none, for example because the radio
    /// got another name in its Menu 935, or finds several.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::bluetooth_at("00:11:22:33:44:55".parse()?)?;
    /// println!("{}", radio.read_status().await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Before each connection it asks the radio for the channel of its serial port.
    /// To name that yourself, use [`Self::with_host`].
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NoBluetooth`] on Windows, where a paired radio has a
    /// port for [`Self::at`].
    #[cfg(feature = "bluetooth")]
    pub fn bluetooth_at(address: BluetoothAddress) -> Result<Self, FindError> {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return Err(FindError::NoBluetooth);
        }
        let endpoint = Endpoint::Bluetooth {
            address,
            channel: None,
        };
        Ok(Self::with_host(SystemControlHost::new(), endpoint))
    }
}

impl<H: ControlHost> TmD750<H> {
    /// [`TmD750::find`] with a host of your own, which opens and closes the port
    /// and can record what is sent.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TmD750::find`].
    pub fn find_with(mut host: H) -> Result<Self, FindError> {
        let ports = host.enumerate()?;
        let endpoint = match only_port(&ports, Interface::MainUnitUsb)? {
            Some(endpoint) => Some(endpoint),
            None => only_port(&ports, Interface::PanelUsb)?,
        };
        let endpoint = endpoint.ok_or(FindError::NoRadio)?;
        Ok(Self::with_host(host, endpoint.clone().into()))
    }

    /// [`TmD750::find_port`] with a host of your own.
    pub(super) fn find_port_with(mut host: H, role: UsbRole) -> Result<Self, FindError> {
        let ports = host.enumerate()?;
        let endpoint = match role {
            UsbRole::MainUnit => only_port(&ports, Interface::MainUnitUsb)?,
            UsbRole::OperationPanel => only_port(&ports, Interface::PanelUsb)?,
            UsbRole::MassStorage => None,
        };
        let endpoint = endpoint.ok_or(FindError::NoPort { role })?;
        Ok(Self::with_host(host, endpoint.clone().into()))
    }

    /// [`TmD750::at`] with a host of your own.
    pub(super) fn at_with(mut host: H, port: &str) -> Result<Self, FindError> {
        let mut ports = host.enumerate()?;
        ports.retain(|port| port.interface().is_some());
        if let Some(endpoint) = named_port(port, &ports) {
            let mut radio = Self::with_host(host, endpoint.clone().into());
            radio.others = OtherRadios::beside(endpoint, &ports);
            return Ok(radio);
        }
        ports.retain(SerialCandidate::is_tmd750);
        Err(FindError::NotTmD750 {
            port: port.to_owned(),
            ports: ports.into_iter().map(|port| port.path).collect(),
        })
    }
}

/// The port of this kind among `ports`, if there is one.
///
/// # Errors
///
/// Returns [`FindError::Several`] when there is more than one.
pub(super) fn only_port(
    ports: &[SerialCandidate],
    interface: Interface,
) -> Result<Option<&SerialCandidate>, FindError> {
    let mut found = ports
        .iter()
        .filter(|port| port.interface() == Some(interface));
    let first = found.next();
    match (first, found.next()) {
        (Some(first), Some(second)) => Err(FindError::Several {
            ports: [first, second]
                .into_iter()
                .chain(found)
                .map(|port| port.path.clone())
                .collect(),
        }),
        (first, _) => Ok(first),
    }
}

/// The address of the radio among the devices that are paired with this Mac.
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
async fn paired_radio() -> Result<BluetoothAddress, FindError> {
    let paired = crate::transport::paired_devices().await?;
    let named: Vec<(BluetoothAddress, &str)> = paired
        .iter()
        .map(|device| (device.address().clone(), device.display_name()))
        .collect();
    radio_among(&named)
}

/// Only the Bluetooth daemon of Linux knows the paired devices.
#[cfg(all(feature = "bluetooth", target_os = "linux"))]
fn paired_radio() -> impl Future<Output = Result<BluetoothAddress, FindError>> {
    std::future::ready(Err(FindError::NoPairedList))
}

/// This library has no Bluetooth connections on this system.
#[cfg(all(
    feature = "bluetooth",
    not(any(target_os = "macos", target_os = "linux"))
))]
fn paired_radio() -> impl Future<Output = Result<BluetoothAddress, FindError>> {
    std::future::ready(Err(FindError::NoBluetooth))
}

/// The address of the one device in `paired` that has a name of the radio.
#[cfg(any(all(feature = "bluetooth", target_os = "macos"), test))]
pub(super) fn radio_among<A>(paired: &[(A, &str)]) -> Result<A, FindError>
where
    A: Clone + PartialEq + fmt::Display,
{
    select_paired_device(paired.iter().cloned()).map_err(|error| match error {
        BluetoothSelectionError::NoCandidate => FindError::NotPaired {
            paired: paired
                .iter()
                .map(|(address, name)| format!("{name:?} ({address})"))
                .collect(),
        },
        BluetoothSelectionError::Ambiguous { candidates } => {
            FindError::SeveralPaired { radios: candidates }
        }
    })
}
