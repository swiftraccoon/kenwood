//! Connections that a program opens itself.
//!
//! [`TmD750`](crate::TmD750) finds the radio and opens a connection for each
//! call. For a connection of your own, open the port inside a Tokio runtime,
//! and give it to [`Radio`](crate::Radio):
//!
//! ```rust,no_run
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort};
//! use kenwood_tmd750::{Band, Radio};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let port = RadioPort::open("/dev/cu.usbmodem101", DEFAULT_BAUD)?;
//!     let mut radio = Radio::new(port);
//!     println!("{}", radio.identify_or_end_kiss().await?);
//!     println!("Band A: {}", radio.get_operating_mode(Band::A).await?);
//!     radio.close().await?;
//!     Ok(())
//! }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | find the port | [`discover_serial`], [`named_port`] |
//! | find the other USB port of the radio | [`other_ports`] |
//! | connect over Bluetooth | [`RadioPort::connect`] with an [`Endpoint`], and [`bluetooth`] to find the radio among the paired devices |
//! | find the port again after the radio was gone from USB | [`readiness`](crate::radio::readiness), or [`reenumeration`] |
//!
//! The main unit and the operation panel each have a USB port, and the panel
//! has Bluetooth. The radio takes commands on all three. The USB ids tell which
//! port is which. That the radio is a TM-D750 is only certain after
//! [`Radio::identify`](crate::Radio::identify), which asks it. The user manual
//! says that it does not support a USB hub.

use std::num::NonZeroU32;

use kenwood_transport::TransportError;

pub use endpoint::{Endpoint, Interface};
pub use port::RadioPort;
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
pub(crate) use port::paired_devices;

pub mod bluetooth;
mod endpoint;
#[cfg(test)]
pub(crate) mod fixture;
mod port;
pub mod reenumeration;

/// The USB vendor id of JVCKENWOOD.
pub const KENWOOD_VID: u16 = 0x2166;
/// The USB product id of the main unit.
pub const TMD750_MAIN_PID: u16 = 0x9030;
/// The USB product id of the operation panel.
pub const TMD750_PANEL_PID: u16 = 0x9032;
/// The USB product id of the radio as a drive with its microSD card.
pub const TMD750_MSC_PID: u16 = 0x9033;
/// The speed of the port, 9600 baud. MCP-D750 uses it as well.
pub const DEFAULT_BAUD: NonZeroU32 = NonZeroU32::new(9600).unwrap();

/// What a TM-D750 is on USB. Each has a product id of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbRole {
    /// The port of the main unit, [`TMD750_MAIN_PID`].
    MainUnit,
    /// The port of the operation panel, [`TMD750_PANEL_PID`].
    OperationPanel,
    /// The drive with the microSD card, [`TMD750_MSC_PID`].
    MassStorage,
}

/// A serial port of the computer, and what USB says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialCandidate {
    /// Its path, such as `/dev/cu.usbmodem101`, or its name, such as `COM5`.
    pub path: String,
    /// The USB vendor id, for a port on USB.
    pub vid: Option<u16>,
    /// The USB product id, for a port on USB.
    pub pid: Option<u16>,
}

impl SerialCandidate {
    /// Whether it belongs to a USB device of JVCKENWOOD.
    #[must_use]
    pub fn is_kenwood(&self) -> bool {
        self.vid == Some(KENWOOD_VID)
    }

    /// Which part of a TM-D750 it is, by its USB ids, or `None` for any other port.
    #[must_use]
    pub const fn usb_role(&self) -> Option<UsbRole> {
        match (self.vid, self.pid) {
            (Some(KENWOOD_VID), Some(TMD750_MAIN_PID)) => Some(UsbRole::MainUnit),
            (Some(KENWOOD_VID), Some(TMD750_PANEL_PID)) => Some(UsbRole::OperationPanel),
            (Some(KENWOOD_VID), Some(TMD750_MSC_PID)) => Some(UsbRole::MassStorage),
            _ => None,
        }
    }

    /// Whether it is a part of a TM-D750, by its USB ids.
    #[must_use]
    pub const fn is_tmd750(&self) -> bool {
        self.usb_role().is_some()
    }
}

/// List the serial ports of the computer, each once: those of a TM-D750 first,
/// then others of JVCKENWOOD, then all others. It opens none of them.
///
/// macOS has two names for each port, `/dev/cu.` and `/dev/tty.` with the same
/// ending. This lists the first.
///
/// # Errors
///
/// Returns [`TransportError::Open`] when the system cannot list the ports.
pub fn discover_serial() -> Result<Vec<SerialCandidate>, TransportError> {
    let ports = tokio_serial::available_ports().map_err(|error| TransportError::Open {
        path: "<enumeration>".to_owned(),
        source: error.into(),
    })?;
    let candidates = ports.into_iter().map(|port| {
        let (vid, pid) = match &port.port_type {
            tokio_serial::SerialPortType::UsbPort(usb) => (Some(usb.vid), Some(usb.pid)),
            _ => (None, None),
        };
        SerialCandidate {
            path: port.port_name,
            vid,
            pid,
        }
    });
    Ok(prioritize(without_second_names(candidates)))
}

/// Keep `/dev/cu.` of the two names that macOS has for a port.
fn without_second_names(
    candidates: impl IntoIterator<Item = SerialCandidate>,
) -> Vec<SerialCandidate> {
    let mut ports: Vec<SerialCandidate> = Vec::new();
    for candidate in candidates {
        let other = ports.iter_mut().find(|port| {
            port.path == candidate.path || is_second_macos_name(&port.path, &candidate.path)
        });
        match other {
            None => ports.push(candidate),
            Some(port) if candidate.path.starts_with("/dev/cu.") => *port = candidate,
            Some(_) => {}
        }
    }
    ports
}

/// Whether `first` and `second` are the two names that macOS has for one port.
fn is_second_macos_name(first: &str, second: &str) -> bool {
    let is_pair = |first: &str, second: &str| {
        first
            .strip_prefix("/dev/cu.")
            .is_some_and(|name| second.strip_prefix("/dev/tty.") == Some(name))
    };
    is_pair(first, second) || is_pair(second, first)
}

/// The port in `ports`, a list of [`discover_serial`], that `path` names.
///
/// `path` is the path of the port, the other name that macOS has for it, or a
/// symbolic link to it, such as `/dev/serial/by-id/usb-...` on Linux.
///
/// ```no_run
/// use kenwood_tmd750::transport::{discover_serial, named_port};
///
/// let ports = discover_serial()?;
/// if let Some(port) = named_port("/dev/tty.usbmodem101", &ports) {
///     assert_eq!(port.path, "/dev/cu.usbmodem101");
/// }
/// # Ok::<(), kenwood_transport::TransportError>(())
/// ```
#[must_use]
pub fn named_port<'a>(path: &str, ports: &'a [SerialCandidate]) -> Option<&'a SerialCandidate> {
    let listed = |path: &str| {
        let is_named =
            |port: &&SerialCandidate| port.path == path || is_second_macos_name(&port.path, path);
        ports.iter().find(is_named)
    };
    listed(path).or_else(|| listed(std::fs::canonicalize(path).ok()?.to_str()?))
}

/// The USB ports of the radio besides `endpoint` in `ports`, a list of
/// [`discover_serial`]: that of the main unit, then that of the operation panel.
///
/// A program that uses [programming mode](crate::radio::programming) itself
/// keeps them open meanwhile, so that no other program sends anything there.
///
/// Nothing tells which ports belong to the same radio. So this leaves out ports
/// of which there are several of one kind, and returns none when `endpoint` is
/// such a port. One that is returned can still be that of another radio.
///
/// ```
/// use kenwood_tmd750::transport::{Endpoint, KENWOOD_VID, SerialCandidate, other_ports};
/// use kenwood_tmd750::transport::{TMD750_MAIN_PID, TMD750_PANEL_PID};
///
/// let port = |path: &str, pid| SerialCandidate {
///     path: path.to_owned(),
///     vid: Some(KENWOOD_VID),
///     pid: Some(pid),
/// };
/// let main_unit = port("COM5", TMD750_MAIN_PID);
/// let panel = port("COM6", TMD750_PANEL_PID);
/// let ports = [main_unit.clone(), panel.clone()];
/// assert_eq!(other_ports(&Endpoint::from(main_unit), &ports), [&panel]);
/// ```
#[must_use]
pub fn other_ports<'a>(
    endpoint: &Endpoint,
    ports: &'a [SerialCandidate],
) -> Vec<&'a SerialCandidate> {
    let of = |kind| {
        let is_of_kind = move |port: &&SerialCandidate| port.interface() == Some(kind);
        ports.iter().filter(is_of_kind)
    };
    let in_use = |kind| endpoint.interface() == Some(kind);
    let mut kinds = vec![Interface::MainUnitUsb, Interface::PanelUsb];
    if kinds
        .iter()
        .any(|kind| in_use(*kind) && of(*kind).count() > 1)
    {
        return Vec::new();
    }
    kinds.retain(|kind| !in_use(*kind) && of(*kind).count() == 1);
    kinds.into_iter().flat_map(of).collect()
}

/// Put ports into the order of [`discover_serial`]. Those of the same kind keep
/// their order.
#[must_use]
pub fn prioritize(candidates: Vec<SerialCandidate>) -> Vec<SerialCandidate> {
    let (tmd750, remainder): (Vec<_>, Vec<_>) =
        candidates.into_iter().partition(SerialCandidate::is_tmd750);
    let (kenwood, other): (Vec<_>, Vec<_>) =
        remainder.into_iter().partition(SerialCandidate::is_kenwood);
    tmd750.into_iter().chain(kenwood).chain(other).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_unit(path: &str) -> SerialCandidate {
        SerialCandidate {
            path: path.to_owned(),
            vid: Some(KENWOOD_VID),
            pid: Some(TMD750_MAIN_PID),
        }
    }

    #[test]
    fn each_port_is_listed_once_and_in_order() {
        let ports = [
            "/dev/tty.usbmodem101",
            "/dev/cu.usbmodem201",
            "/dev/cu.usbmodem101",
            "/dev/tty.usbmodem201",
            "/dev/cu.usbmodem201",
            "/dev/ttyACM0",
            "/dev/cu.ttyACM0",
        ]
        .map(main_unit);
        let paths: Vec<String> = without_second_names(ports)
            .into_iter()
            .map(|port| port.path)
            .collect();
        assert_eq!(
            paths,
            [
                "/dev/cu.usbmodem101",
                "/dev/cu.usbmodem201",
                "/dev/ttyACM0",
                "/dev/cu.ttyACM0",
            ]
        );
    }

    #[test]
    fn a_port_is_named_by_its_path_or_the_other_macos_name() {
        let ports = ["/dev/cu.usbmodem101", "/dev/ttyACM0", "COM5"].map(main_unit);
        for (path, found) in [
            ("/dev/cu.usbmodem101", Some("/dev/cu.usbmodem101")),
            ("/dev/tty.usbmodem101", Some("/dev/cu.usbmodem101")),
            ("/dev/ttyACM0", Some("/dev/ttyACM0")),
            ("COM5", Some("COM5")),
            ("COM6", None),
            ("/dev/cu.usbmodem10", None),
            ("/dev/tty.", None),
            ("", None),
        ] {
            let named = named_port(path, &ports).map(|port| port.path.as_str());
            assert_eq!(named, found, "{path}");
        }
    }

    #[test]
    fn the_other_ports_are_those_of_the_only_radio() -> Result<(), Box<dyn std::error::Error>> {
        let panel = |path: &str| SerialCandidate {
            pid: Some(TMD750_PANEL_PID),
            ..main_unit(path)
        };
        let unknown = |path: &str| SerialCandidate {
            path: path.to_owned(),
            vid: Some(0x1234),
            pid: Some(1),
        };
        let at = Endpoint::from;
        let paired = Endpoint::Bluetooth {
            address: "00:11:22:33:44:55".parse()?,
            channel: None,
        };
        let (one, two) = (["main"], ["main", "main 2"]);
        for (endpoint, main_units, panels, others) in [
            (
                at(main_unit("main")),
                &one[..],
                &["panel"][..],
                &["panel"][..],
            ),
            (at(panel("panel")), &one, &["panel"], &["main"]),
            (at(main_unit("main")), &one, &[], &[]),
            (at(main_unit("main")), &one, &["panel", "panel 2"], &[]),
            (at(main_unit("main")), &two, &["panel"], &[]),
            (at(panel("panel")), &two, &["panel"], &[]),
            (paired.clone(), &one, &["panel"], &["main", "panel"]),
            (paired, &two, &["panel"], &["panel"]),
            (at(unknown("other")), &one, &["panel"], &["main", "panel"]),
        ] {
            let mut ports = vec![unknown("other"), unknown("other 2")];
            ports.extend(panels.iter().map(|path| panel(path)));
            ports.extend(main_units.iter().map(|path| main_unit(path)));
            let found = other_ports(&endpoint, &ports);
            let paths: Vec<&str> = found.iter().map(|port| port.path.as_str()).collect();
            assert_eq!(paths, others, "{endpoint}: {main_units:?}, {panels:?}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_port_is_named_by_a_symbolic_link() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir()
            .canonicalize()?
            .join(format!("tmd750-link-{}", std::process::id()));
        std::fs::create_dir(&folder)?;
        let (device, link) = (folder.join("ttyACM0"), folder.join("by-id"));
        std::fs::write(&device, [])?;
        std::os::unix::fs::symlink("ttyACM0", &link)?;
        let device = device.to_str().ok_or("not text")?;
        let ports = [main_unit("/dev/ttyACM1"), main_unit(device)];
        let named = named_port(link.to_str().ok_or("not text")?, &ports).cloned();
        std::fs::remove_dir_all(&folder)?;
        assert_eq!(named.as_ref(), ports.last());
        Ok(())
    }

    #[test]
    fn usb_roles_follow_the_kenwood_product_ids_only() {
        let candidate = |vid, pid| SerialCandidate {
            path: "/dev/cu.test".to_owned(),
            vid,
            pid,
        };
        for (vid, pid, role) in [
            (
                Some(KENWOOD_VID),
                Some(TMD750_MAIN_PID),
                Some(UsbRole::MainUnit),
            ),
            (
                Some(KENWOOD_VID),
                Some(TMD750_PANEL_PID),
                Some(UsbRole::OperationPanel),
            ),
            (
                Some(KENWOOD_VID),
                Some(TMD750_MSC_PID),
                Some(UsbRole::MassStorage),
            ),
            (Some(KENWOOD_VID), Some(0x9023), None),
            (Some(0x1234), Some(TMD750_PANEL_PID), None),
            (None, None, None),
        ] {
            let candidate = candidate(vid, pid);
            assert_eq!(candidate.usb_role(), role, "{vid:?}/{pid:?}");
            assert_eq!(candidate.is_tmd750(), role.is_some(), "{vid:?}/{pid:?}");
        }
    }

    #[test]
    fn the_product_ids_are_pinned() {
        assert_eq!(TMD750_MAIN_PID, 0x9030);
        assert_eq!(TMD750_PANEL_PID, 0x9032);
        assert_eq!(TMD750_MSC_PID, 0x9033);
    }
}
