//! A serial port that is not open yet.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use kenwood_transport::TransportError;

use super::SerialTransport;
use crate::types::PcOutputInterface;

/// Why [`SerialEndpoint::unique`] returns no port.
#[derive(Debug, thiserror::Error)]
pub enum SerialSelectionError {
    /// There are several ports. Let the user choose one of them.
    #[error("multiple serial endpoints, select a port explicitly from {paths:?}")]
    Ambiguous {
        /// Their names.
        paths: Vec<String>,
    },
    /// The name of a port is empty or has a NUL byte.
    #[error(transparent)]
    Invalid(#[from] TransportError),
}

/// The name of a serial port, and whether it leads over USB or Bluetooth.
///
/// ```no_run
/// # #[tokio::main]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
/// use kenwood_thd75::types::PcOutputInterface;
///
/// let ports = SerialTransport::discover_usb()?;
/// let port = SerialEndpoint::unique(ports, PcOutputInterface::Usb)?.ok_or("no radio")?;
/// let transport = port.open(SerialTransport::DEFAULT_BAUD)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialEndpoint {
    path: String,
    interface: PcOutputInterface,
}

impl SerialEndpoint {
    /// Takes the name of a port, such as `COM5`. This does not open it.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the name is empty or has a NUL byte.
    pub fn new(path: String, interface: PcOutputInterface) -> Result<Self, TransportError> {
        if path.is_empty() || path.contains('\0') {
            return Err(TransportError::Open {
                path,
                source: std::io::ErrorKind::InvalidInput.into(),
            });
        }
        Ok(Self { path, interface })
    }

    /// Takes the only port of a search, or returns `None` if there is none.
    ///
    /// The search is [`SerialTransport::discover_usb`] or
    /// [`SerialTransport::discover_bluetooth`]. macOS has two names for each port,
    /// `/dev/cu.…` and `/dev/tty.…`. This counts them as one port and takes the
    /// first.
    ///
    /// # Errors
    ///
    /// Returns [`SerialSelectionError::Ambiguous`] for several ports, and
    /// [`SerialSelectionError::Invalid`] for a name that [`new`](Self::new)
    /// refuses.
    pub fn unique(
        ports: Vec<tokio_serial::SerialPortInfo>,
        interface: PcOutputInterface,
    ) -> Result<Option<Self>, SerialSelectionError> {
        let mut paths = BTreeMap::new();
        for port in ports {
            let path = Self::new(port.port_name, interface)?.path;
            let key = path
                .strip_prefix("/dev/tty.")
                .map_or_else(|| path.clone(), |suffix| format!("/dev/cu.{suffix}"));
            if path == key {
                let _old = paths.insert(key, path);
            } else {
                let _alias = paths.entry(key).or_insert(path);
            }
        }
        if paths.len() > 1 {
            return Err(SerialSelectionError::Ambiguous {
                paths: paths.into_values().collect(),
            });
        }
        Ok(paths
            .into_values()
            .next()
            .map(|path| Self { path, interface }))
    }

    /// Returns the name of the port.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns whether the port leads over USB or Bluetooth.
    #[must_use]
    pub const fn interface(&self) -> PcOutputInterface {
        self.interface
    }

    /// Opens the port. The baud rate counts for USB only; Bluetooth always has 9600
    /// baud and RTS/CTS.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the port cannot be opened, or outside a
    /// Tokio runtime with I/O.
    pub fn open(&self, usb_baud: NonZeroU32) -> Result<SerialTransport, TransportError> {
        SerialTransport::open_classified(
            &self.path,
            usb_baud,
            self.interface == PcOutputInterface::Bluetooth,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(name: &str) -> tokio_serial::SerialPortInfo {
        tokio_serial::SerialPortInfo {
            port_name: name.to_owned(),
            port_type: tokio_serial::SerialPortType::Unknown,
        }
    }

    #[test]
    fn select_aliases_and_reject_distinct_radios() -> Result<(), Box<dyn std::error::Error>> {
        let usb = PcOutputInterface::Usb;
        let alias = port("/dev/tty.usbmodem1");
        let callout = port("/dev/cu.usbmodem1");
        let selected =
            SerialEndpoint::unique(vec![alias, callout.clone()], usb)?.ok_or("missing alias")?;
        assert_eq!(selected.path(), callout.port_name, "callout required");
        let result = SerialEndpoint::unique(vec![callout, port("/dev/cu.usbmodem2")], usb);
        assert!(
            matches!(result, Err(SerialSelectionError::Ambiguous { ref paths }) if paths.len() == 2),
            "{result:?}"
        );
        assert!(
            matches!(
                SerialEndpoint::unique(vec![port("")], usb),
                Err(SerialSelectionError::Invalid(_))
            ),
            "empty port accepted"
        );
        let bt = SerialEndpoint::unique(vec![port("COM7")], PcOutputInterface::Bluetooth)?
            .ok_or("missing port")?;
        assert_eq!(
            bt.interface(),
            PcOutputInterface::Bluetooth,
            "lost SPP preset"
        );
        Ok(())
    }
}
