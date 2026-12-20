//! Connections that a program opens itself.
//!
//! [`UsbRadio`](crate::UsbRadio) finds the radio and opens a connection for
//! each call. For a connection of your own, open the port inside a Tokio
//! runtime, give it to [`Radio`](crate::Radio), and close it at the end, also
//! after an error:
//!
//! ```rust,no_run
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, open_serial};
//! use kenwood_tmd750::{Band, Error, OperatingMode, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn mode_of_band_a<T: Transport>(radio: &mut Radio<T>) -> Result<OperatingMode, Error> {
//!     let _identity = radio.identify().await?;
//!     radio.get_operating_mode(Band::A).await
//! }
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut radio = Radio::new(open_serial("/dev/cu.usbmodem101", DEFAULT_BAUD)?);
//!     let mode = mode_of_band_a(&mut radio).await;
//!     let closed = radio.into_transport().close().await;
//!     println!("Band A: {}", mode?);
//!     closed?;
//!     Ok(())
//! }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | find the port | [`discover_serial`] |
//! | find the radio among the paired Bluetooth devices | [`bluetooth`] |
//! | find the port again after the radio was gone from USB | [`readiness`](crate::radio::readiness), or [`reenumeration`] |
//!
//! The main unit and the operation panel each have a USB port, and the radio
//! takes commands on both. The USB ids tell which port is which. That the radio
//! is a TM-D750 is only certain after
//! [`Radio::identify`](crate::Radio::identify), which asks it.

use std::num::NonZeroU32;

use kenwood_transport::serial::{
    CloseMode, FlowControl, LineState, SerialOptions, SerialTransport as SerialIo,
};
use kenwood_transport::{Transport, TransportError};

pub mod bluetooth;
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

/// List the serial ports of the computer: those of a TM-D750 first, then others
/// of JVCKENWOOD, then all others. It opens none of them.
///
/// macOS has two names for each port and lists both;
/// [`deduplicate_aliases`](reenumeration::deduplicate_aliases) keeps one.
///
/// # Errors
///
/// Returns [`TransportError::Open`] when the system cannot list the ports.
pub fn discover_serial() -> Result<Vec<SerialCandidate>, TransportError> {
    let ports = tokio_serial::available_ports().map_err(|error| TransportError::Open {
        path: "<enumeration>".to_owned(),
        source: error.into(),
    })?;
    let candidates = ports
        .into_iter()
        .map(|port| {
            let (vid, pid) = match &port.port_type {
                tokio_serial::SerialPortType::UsbPort(usb) => (Some(usb.vid), Some(usb.pid)),
                _ => (None, None),
            };
            SerialCandidate {
                path: port.port_name,
                vid,
                pid,
            }
        })
        .collect();
    Ok(prioritize(candidates))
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

/// A serial port with the settings that the radio needs: flow control with RTS
/// and CTS, and DTR and RTS switched on.
///
/// [`Transport::reopen`] returns [`TransportError::ReopenUnsupported`]: when a
/// port comes back, another device can have its path. Open it anew, and
/// [identify](crate::Radio::identify) the radio again.
#[derive(Debug)]
pub struct SerialTransport {
    inner: SerialIo,
}

impl SerialTransport {
    /// Open the port at `path`.
    ///
    /// This blocks the thread until the operating system has opened the port. It
    /// sends nothing to the radio.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] when the port does not open or does not
    /// take the settings, and outside a Tokio runtime.
    ///
    /// # Panics
    ///
    /// Panics in a Tokio runtime that was built without I/O.
    pub fn open(path: &str, baud: NonZeroU32) -> Result<Self, TransportError> {
        Ok(Self {
            inner: SerialIo::open(path, serial_options(baud))?,
        })
    }
}

impl Transport for SerialTransport {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.inner.write(data).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.inner.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.inner.set_baud_rate(baud)
    }
}

/// The settings that the radio needs.
const fn serial_options(baud: NonZeroU32) -> SerialOptions {
    SerialOptions {
        baud,
        flow_control: FlowControl::Hardware,
        dtr: LineState::Assert,
        rts: LineState::Assert,
        close_mode: CloseMode::Shutdown,
    }
}

/// Open the port at `path`, as [`SerialTransport::open`] does.
///
/// # Errors
///
/// Returns the errors of [`SerialTransport::open`].
///
/// # Panics
///
/// Panics in a Tokio runtime that was built without I/O.
pub fn open_serial(path: &str, baud: NonZeroU32) -> Result<SerialTransport, TransportError> {
    SerialTransport::open(path, baud)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn hardware_serial_settings_are_pinned() {
        let options = serial_options(DEFAULT_BAUD);
        assert_eq!(DEFAULT_BAUD.get(), 9600);
        assert_eq!(options.baud, DEFAULT_BAUD);
        assert!(matches!(options.flow_control, FlowControl::Hardware));
        assert!(matches!(options.dtr, LineState::Assert));
        assert!(matches!(options.rts, LineState::Assert));
        assert!(matches!(options.close_mode, CloseMode::Shutdown));
        assert_eq!(TMD750_MAIN_PID, 0x9030);
        assert_eq!(TMD750_PANEL_PID, 0x9032);
        assert_eq!(TMD750_MSC_PID, 0x9033);
    }

    #[test]
    fn open_without_a_runtime_is_a_typed_error() {
        let result = SerialTransport::open("/dev/tmd750-test", DEFAULT_BAUD);
        assert!(
            matches!(result, Err(TransportError::Open { .. })),
            "{result:?}"
        );
    }
}
