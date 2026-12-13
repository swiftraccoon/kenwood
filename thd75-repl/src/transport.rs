//! Transport discovery and connection.
//!
//! Initial discovery prefers USB, then Bluetooth. Reopening a session must
//! retain its selected physical identity instead of repeating discovery.
//! macOS Bluetooth uses the process-isolated native RFCOMM transport;
//! Linux accepts exact RFCOMM addresses. Linux and Windows support serial SPP.

use std::num::NonZeroU32;

use kenwood_thd75::transport::{EitherTransport, SerialEndpoint, SerialTransport};
use kenwood_thd75::types::PcOutputInterface;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use kenwood_transport::bluetooth::BluetoothAddress;

#[derive(Debug)]
enum OpenError {
    InterfaceRequiresPort,
    InterfaceConflict {
        path: String,
        explicit: PcOutputInterface,
        enumerated: PcOutputInterface,
    },
    #[cfg(any(target_os = "macos", test))]
    InvalidBluetoothSelector {
        selector: String,
    },
    #[cfg(any(target_os = "macos", test))]
    UnpairedBluetooth {
        address: BluetoothAddress,
        options: String,
    },
    #[cfg(target_os = "macos")]
    InventoryChanged,
    #[cfg(target_os = "macos")]
    Bluetooth(kenwood_transport::TransportError),
    #[cfg(not(target_os = "macos"))]
    NoRadio,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InterfaceRequiresPort => {
                f.write_str("--port-interface requires a concrete --port path")
            }
            Self::InterfaceConflict {
                path,
                explicit,
                enumerated,
            } => write!(
                f,
                "--port-interface {explicit} conflicts with the enumerated {enumerated} endpoint {path}"
            ),
            #[cfg(any(target_os = "macos", test))]
            Self::InvalidBluetoothSelector { selector } => write!(
                f,
                "macOS native Bluetooth cannot preserve the physical identity of selector {selector:?}. \
                 Pass an exact paired Bluetooth address, for example \
                 --port 00-11-22-33-44-55 --port-interface bluetooth"
            ),
            #[cfg(any(target_os = "macos", test))]
            Self::UnpairedBluetooth { address, options } => write!(
                f,
                "Bluetooth address {address} is not in the paired-device inventory. {options}"
            ),
            #[cfg(target_os = "macos")]
            Self::InventoryChanged => {
                f.write_str("paired Bluetooth selection changed during resolution")
            }
            #[cfg(target_os = "macos")]
            Self::Bluetooth(error) => write!(
                f,
                "Bluetooth connection failed: {error}. \
                Check pairing and whether another application holds the connection"
            ),
            #[cfg(not(target_os = "macos"))]
            Self::NoRadio => {
                f.write_str("no TH-D75 found on USB or Bluetooth; use --port to specify")
            }
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Bluetooth(error) => Some(error),
            Self::InterfaceRequiresPort | Self::InterfaceConflict { .. } => None,
            #[cfg(any(target_os = "macos", test))]
            Self::InvalidBluetoothSelector { .. } | Self::UnpairedBluetooth { .. } => None,
            #[cfg(target_os = "macos")]
            Self::InventoryChanged => None,
            #[cfg(not(target_os = "macos"))]
            Self::NoRadio => None,
        }
    }
}

/// Provenance of the physical endpoint used for Menu 985 routing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndpointInterface {
    /// Auto-discovery or an explicit CLI value proved the interface.
    Known(PcOutputInterface),
    /// An explicit serial path such as a Windows `COM` port did not carry
    /// enough metadata to distinguish USB from Bluetooth.
    UnspecifiedExplicitPort,
}

/// One opened radio transport together with the physical PC interface it
/// represents in the TH-D75 menu model.
pub(crate) struct OpenedTransport {
    /// Operator-facing endpoint label.
    pub(crate) label: String,
    /// Open byte transport.
    pub(crate) transport: EitherTransport,
    /// Menu 985 value required to route DV Gateway to this endpoint.
    pub(crate) endpoint_interface: EndpointInterface,
}

/// Discover and open a transport to the radio.
///
/// Priority order:
/// 1. Explicit `--port` if provided
/// 2. USB CDC-ACM auto-discovery
/// 3. Native Bluetooth (macOS: `IOBluetooth` RFCOMM)
/// 4. Serial BT SPP ports (Linux/Windows only; skipped on macOS)
pub(crate) fn discover_and_open(
    port: Option<&str>,
    baud: NonZeroU32,
    explicit_interface: Option<PcOutputInterface>,
) -> super::AppResult<OpenedTransport> {
    if explicit_interface.is_some() && port.is_none_or(|path| path == "auto") {
        return Err(OpenError::InterfaceRequiresPort.into());
    }
    // Explicit port.
    if let Some(path) = port
        && path != "auto"
    {
        return open_explicit(path, baud, explicit_interface);
    }

    // Auto-discover: USB first.
    let usb_ports = SerialTransport::discover_usb()?;
    if let Some(port) = SerialEndpoint::unique(usb_ports, PcOutputInterface::Usb)? {
        let transport = port.open(baud)?;
        return Ok(OpenedTransport {
            label: port.path().to_owned(),
            transport: EitherTransport::Serial(transport),
            endpoint_interface: EndpointInterface::Known(PcOutputInterface::Usb),
        });
    }

    // Bluetooth.
    open_bluetooth(baud)
}

/// Open an explicitly specified port.
fn open_explicit(
    path: &str,
    baud: NonZeroU32,
    explicit_interface: Option<PcOutputInterface>,
) -> super::AppResult<OpenedTransport> {
    let endpoint_interface = resolve_explicit_interface(path, explicit_interface)?;

    #[cfg(target_os = "linux")]
    if let Ok(address) = path.parse::<BluetoothAddress>() {
        let transport = tokio::runtime::Handle::try_current()?
            .block_on(EitherTransport::connect_rfcomm(address))?;
        return Ok(OpenedTransport {
            label: format!("bluetooth:{path}"),
            transport,
            endpoint_interface,
        });
    }

    // On macOS, explicit Bluetooth selection must resolve to one exact paired
    // address before native IOBluetooth opens RFCOMM.
    #[cfg(target_os = "macos")]
    if endpoint_interface == EndpointInterface::Known(PcOutputInterface::Bluetooth) {
        return open_explicit_bluetooth(path);
    }
    let transport = if endpoint_interface == EndpointInterface::Known(PcOutputInterface::Bluetooth)
    {
        SerialTransport::open_bluetooth(path)?
    } else {
        SerialTransport::open_with_baud(path, baud)?
    };
    Ok(OpenedTransport {
        label: path.to_owned(),
        transport: EitherTransport::Serial(transport),
        endpoint_interface,
    })
}

fn resolve_explicit_interface(
    path: &str,
    explicit_interface: Option<PcOutputInterface>,
) -> Result<EndpointInterface, OpenError> {
    reconcile_interface(
        path,
        infer_explicit_serial_interface(path),
        explicit_interface,
    )
}

fn reconcile_interface(
    path: &str,
    inferred_interface: EndpointInterface,
    explicit_interface: Option<PcOutputInterface>,
) -> Result<EndpointInterface, OpenError> {
    match (inferred_interface, explicit_interface) {
        (EndpointInterface::Known(inferred), Some(explicit)) if inferred != explicit => {
            Err(OpenError::InterfaceConflict {
                path: path.to_owned(),
                explicit,
                enumerated: inferred,
            })
        }
        (EndpointInterface::Known(inferred), _) => Ok(EndpointInterface::Known(inferred)),
        (EndpointInterface::UnspecifiedExplicitPort, Some(explicit)) => {
            Ok(EndpointInterface::Known(explicit))
        }
        (EndpointInterface::UnspecifiedExplicitPort, None) => {
            Ok(EndpointInterface::UnspecifiedExplicitPort)
        }
    }
}

/// Infer only from enumerator-backed identity or an unambiguous platform path.
/// A generic explicit path stays unknown instead of silently becoming USB.
fn infer_explicit_serial_interface(path: &str) -> EndpointInterface {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if path.parse::<BluetoothAddress>().is_ok() {
        return EndpointInterface::Known(PcOutputInterface::Bluetooth);
    }
    if SerialTransport::is_bluetooth_port(path) {
        return EndpointInterface::Known(PcOutputInterface::Bluetooth);
    }
    let matches_path = |name: &str| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case(path)
        } else {
            name == path
        }
    };
    if SerialTransport::discover_usb()
        .is_ok_and(|ports| ports.iter().any(|port| matches_path(&port.port_name)))
    {
        return EndpointInterface::Known(PcOutputInterface::Usb);
    }
    if SerialTransport::discover_bluetooth()
        .is_ok_and(|ports| ports.iter().any(|port| matches_path(&port.port_name)))
    {
        return EndpointInterface::Known(PcOutputInterface::Bluetooth);
    }
    EndpointInterface::UnspecifiedExplicitPort
}

/// Open one explicitly selected macOS Bluetooth device by exact address.
///
/// A `/dev/cu.*` Bluetooth node is not an identity that native `IOBluetooth`
/// can preserve: opening the default display name could silently select a
/// different paired radio. Resolve the caller's address against the bounded
/// paired-device inventory, then hand that exact record to the native helper.
#[cfg(target_os = "macos")]
fn open_explicit_bluetooth(selector: &str) -> super::AppResult<OpenedTransport> {
    if selector.parse::<BluetoothAddress>().is_err() {
        return Err(OpenError::InvalidBluetoothSelector {
            selector: selector.to_owned(),
        }
        .into());
    }
    let devices = kenwood_transport::bluetooth::BluetoothTransport::paired_devices()?;
    let identities: Vec<_> = devices
        .iter()
        .map(|device| (device.address().as_str(), device.display_name()))
        .collect();
    let selected_index = resolve_exact_paired_device_index(selector, &identities)?;
    let selected = devices
        .get(selected_index)
        .ok_or(OpenError::InventoryChanged)?;
    let helper_executable = std::env::current_exe()?;
    let transport = kenwood_thd75::BluetoothTransport::open_paired_device_with_helper_executable(
        selected,
        helper_executable,
    )?;
    Ok(OpenedTransport {
        label: format!(
            "bluetooth:{} ({})",
            selected.display_name(),
            selected.address()
        ),
        transport: EitherTransport::Bluetooth(transport),
        endpoint_interface: EndpointInterface::Known(PcOutputInterface::Bluetooth),
    })
}

/// Resolve only a syntactically exact Bluetooth address to one paired record.
/// Display names and serial-device paths are diagnostics, never selectors.
#[cfg(any(target_os = "macos", test))]
fn resolve_exact_paired_device_index(
    selector: &str,
    devices: &[(&str, &str)],
) -> Result<usize, OpenError> {
    let options = paired_bluetooth_options(devices);
    let Ok(address) = selector.parse::<BluetoothAddress>() else {
        return Err(OpenError::InvalidBluetoothSelector {
            selector: selector.to_owned(),
        });
    };
    devices
        .iter()
        .position(|(paired_address, _)| paired_address.eq_ignore_ascii_case(address.as_str()))
        .ok_or(OpenError::UnpairedBluetooth { address, options })
}

#[cfg(any(target_os = "macos", test))]
fn paired_bluetooth_options(devices: &[(&str, &str)]) -> String {
    if devices.is_empty() {
        return "No paired Bluetooth devices were reported by macOS.".to_owned();
    }
    let choices: Vec<_> = devices
        .iter()
        .map(|(address, name)| format!("{name:?} at {address}"))
        .collect();
    format!("Paired devices: {}.", choices.join(", "))
}

/// Open a Bluetooth connection using native `IOBluetooth` RFCOMM.
///
/// `_baud` is ignored: the native macOS RFCOMM path negotiates its own
/// line parameters. The model owns retry policy. The transport never tears down
/// an already-connected Bluetooth baseband as a cleanup strategy; an SPP
/// channel owned by another process simply makes this open fail.
#[cfg(target_os = "macos")]
fn open_bluetooth(_baud: NonZeroU32) -> super::AppResult<OpenedTransport> {
    let bt = kenwood_thd75::BluetoothTransport::open(None).map_err(OpenError::Bluetooth)?;
    Ok(OpenedTransport {
        label: format!("bluetooth:{}", bt.address()),
        transport: EitherTransport::Bluetooth(bt),
        endpoint_interface: EndpointInterface::Known(PcOutputInterface::Bluetooth),
    })
}

/// Open a Bluetooth connection via serial BT SPP port discovery.
///
/// Refuse multiple serial candidates before opening a port.
#[cfg(not(target_os = "macos"))]
fn open_bluetooth(baud: NonZeroU32) -> super::AppResult<OpenedTransport> {
    let bt_ports = SerialTransport::discover_bluetooth()?;
    if let Some(port) = SerialEndpoint::unique(bt_ports, PcOutputInterface::Bluetooth)? {
        let transport = port.open(baud)?;
        return Ok(OpenedTransport {
            label: port.path().to_owned(),
            transport: EitherTransport::Serial(transport),
            endpoint_interface: EndpointInterface::Known(PcOutputInterface::Bluetooth),
        });
    }
    Err(OpenError::NoRadio.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAIRED_DEVICES: &[(&str, &str)] = &[
        ("00-11-22-33-44-55", "TH-D75 Shack"),
        ("AA-BB-CC-DD-EE-FF", "TH-D75 Mobile"),
    ];

    #[test]
    fn exact_bluetooth_address_resolves_one_paired_identity() -> super::super::AppResult<()> {
        let selected = resolve_exact_paired_device_index("aa:bb:cc:dd:ee:ff", PAIRED_DEVICES)?;
        assert_eq!(
            selected, 1,
            "a colon-delimited lower-case address must resolve to its canonical paired identity"
        );
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn exact_bluetooth_address_proves_the_interface_without_an_override()
    -> super::super::AppResult<()> {
        let interface = resolve_explicit_interface("AA-BB-CC-DD-EE-FF", None)?;
        assert_eq!(
            interface,
            EndpointInterface::Known(PcOutputInterface::Bluetooth),
            "an exact Bluetooth address identifies a native connection"
        );
        Ok(())
    }

    #[test]
    fn bluetooth_display_name_and_serial_path_are_not_identity_selectors() {
        for selector in ["TH-D75 Shack", "/dev/cu.TH-D75-Shack"] {
            let result = resolve_exact_paired_device_index(selector, PAIRED_DEVICES);
            assert!(
                matches!(result, Err(ref error) if error.to_string().contains("exact paired Bluetooth address")
                    && error.to_string().contains("00-11-22-33-44-55")),
                "non-address selector did not receive exact-address guidance: {result:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_explicit_serial_node_is_rejected_before_native_open() -> super::super::AppResult<()> {
        let error = open_explicit("/dev/cu.TH-D75", SerialTransport::DEFAULT_BAUD, None)
            .err()
            .ok_or("a macOS Bluetooth serial node was silently redirected")?
            .to_string();
        assert!(
            error.contains("cannot preserve the physical identity")
                && error.contains("--port 00-11-22-33-44-55")
                && error.contains("--port-interface bluetooth"),
            "serial-node rejection lost exact-address instructions: {error}"
        );
        Ok(())
    }

    #[test]
    fn unpaired_exact_bluetooth_address_lists_available_identities() {
        let result = resolve_exact_paired_device_index("12-34-56-78-9A-BC", PAIRED_DEVICES);
        assert!(
            matches!(result, Err(ref error) if error.to_string().contains("is not in the paired-device inventory")
                && error.to_string().contains("TH-D75 Shack")
                && error.to_string().contains("AA-BB-CC-DD-EE-FF")),
            "unpaired exact address did not list actionable paired identities: {result:?}"
        );
    }

    #[test]
    fn malformed_bluetooth_addresses_are_never_partially_normalized() {
        for selector in ["00-11:22-33-44-55", "00-11-22-33-44", "GG-11-22-33-44-55"] {
            assert!(
                selector.parse::<BluetoothAddress>().is_err(),
                "malformed selector was accepted: {selector}"
            );
        }
    }

    #[test]
    fn explicit_interface_rejects_known_path_conflicts() -> super::super::AppResult<()> {
        let Err(error) = resolve_explicit_interface("/dev/rfcomm0", Some(PcOutputInterface::Usb))
        else {
            return Err("a known Bluetooth path accepted a USB override".into());
        };
        assert!(
            error.to_string().contains("conflicts"),
            "conflicting override error lost its reason: {error}"
        );
        Ok(())
    }

    #[test]
    fn explicit_interface_qualifies_an_opaque_path() -> super::super::AppResult<()> {
        let interface = reconcile_interface(
            "COM7",
            EndpointInterface::UnspecifiedExplicitPort,
            Some(PcOutputInterface::Bluetooth),
        )?;
        assert_eq!(
            interface,
            EndpointInterface::Known(PcOutputInterface::Bluetooth),
            "the explicit override must qualify an otherwise opaque path"
        );
        Ok(())
    }

    #[test]
    fn opaque_explicit_path_remains_unspecified_without_override() -> super::super::AppResult<()> {
        let interface =
            reconcile_interface("COM7", EndpointInterface::UnspecifiedExplicitPort, None)?;
        assert_eq!(
            interface,
            EndpointInterface::UnspecifiedExplicitPort,
            "an opaque path without an override must remain unresolved"
        );
        Ok(())
    }
}
