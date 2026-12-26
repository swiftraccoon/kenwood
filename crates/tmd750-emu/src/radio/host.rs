//! The ports of an emulated radio for the calls of `kenwood-tmd750` that look
//! for a radio and open its port themselves.

use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_PANEL_PID};
use kenwood_transport::TransportError;

use super::{Connection, EmulatedRadio, Port};
use crate::error::EmuError;

/// Name of the operation panel's USB port.
const PANEL_USB_PATH: &str = "tmd750-emu/panel-usb";

/// A computer with an [`EmulatedRadio`] at its USB port.
///
/// This is a [`ControlHost`], so
/// `kenwood_tmd750::TmD750::find_with` finds the radio with it. The port is
/// listed while the radio runs and has finished its start.
#[derive(Debug, Clone)]
pub struct EmulatedHost {
    radio: EmulatedRadio,
}

impl EmulatedHost {
    pub(super) const fn new(radio: EmulatedRadio) -> Self {
        Self { radio }
    }
}

/// `error` as the operating system reports it.
fn refused(error: EmuError) -> io::Error {
    let kind = match error {
        EmuError::PortInUse { .. } => io::ErrorKind::ResourceBusy,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, error)
}

impl ControlHost for EmulatedHost {
    type Connection = Connection;

    /// The panel's USB port, once the radio has started.
    ///
    /// # Errors
    /// Returns [`TransportError::Disconnected`] when the radio has stopped.
    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let is_ready = self
            .radio
            .is_ready()
            .map_err(|error| TransportError::Disconnected(io::Error::other(error)))?;
        let port = is_ready.then(|| SerialCandidate {
            path: PANEL_USB_PATH.to_owned(),
            vid: Some(KENWOOD_VID),
            pid: Some(TMD750_PANEL_PID),
        });
        Ok(port.into_iter().collect())
    }

    /// Open the panel's USB port. The radio takes any speed.
    ///
    /// # Errors
    /// Returns [`TransportError::Open`] when there is no such port
    /// ([`io::ErrorKind::NotFound`]), when it is open already
    /// ([`io::ErrorKind::ResourceBusy`]), or when the radio has stopped.
    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        _baud: NonZeroU32,
    ) -> Result<Connection, TransportError> {
        let opened = if endpoint.path == PANEL_USB_PATH {
            self.radio.open(Port::PanelUsb).map_err(refused)
        } else {
            Ok(None)
        };
        opened
            .and_then(|connection| connection.ok_or_else(|| io::ErrorKind::NotFound.into()))
            .map_err(|source| TransportError::Open {
                path: endpoint.path.clone(),
                source,
            })
    }

    fn now(&self) -> Duration {
        self.radio.uptime()
    }
}
