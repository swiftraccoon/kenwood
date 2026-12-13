//! Serial endpoint selection before any device is opened.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use kenwood_transport::TransportError;

use super::SerialTransport;
use crate::types::PcOutputInterface;

/// Discovery failed before opening a device.
#[derive(Debug, thiserror::Error)]
pub enum SerialSelectionError {
    /// Paths remaining after alias resolution, in deterministic order.
    #[error("multiple serial endpoints, select a port explicitly from {paths:?}")]
    Ambiguous {
        /// Distinct candidates.
        paths: Vec<String>,
    },
    /// The enumerator returned a malformed path.
    #[error(transparent)]
    Invalid(#[from] TransportError),
}

/// A serial path with the interface preset retained from discovery or selection.
///
/// The preset controls line parameters and reopening. Verify the model with
/// [`crate::Radio::identify`] after opening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialEndpoint {
    path: String,
    interface: PcOutputInterface,
}

impl SerialEndpoint {
    /// Select a named port, including opaque names such as `COM7`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] for an empty or NUL-containing path.
    pub fn new(path: String, interface: PcOutputInterface) -> Result<Self, TransportError> {
        if path.is_empty() || path.contains('\0') {
            return Err(TransportError::Open {
                path,
                source: std::io::ErrorKind::InvalidInput.into(),
            });
        }
        Ok(Self { path, interface })
    }

    /// Select a single port from one discovery result, preferring macOS
    /// callout nodes over their matching tty aliases. Empty input yields `None`.
    ///
    /// # Errors
    ///
    /// Returns [`SerialSelectionError::Ambiguous`] for multiple endpoints
    /// and [`SerialSelectionError::Invalid`] for an unusable path.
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

    /// Serial device name retained for an explicit retry.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Selected line preset, independent of the spelling of the path.
    #[must_use]
    pub const fn interface(&self) -> PcOutputInterface {
        self.interface
    }

    /// Open with the specified USB rate or fixed Bluetooth 9600 baud and RTS/CTS.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the serial device cannot be opened
    /// or the calling thread has no Tokio runtime with I/O enabled.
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
