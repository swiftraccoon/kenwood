//! The ports of an emulated radio for the calls of `kenwood-tmd750` that look
//! for a radio and open its port themselves.

use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::{Endpoint, KENWOOD_VID, SerialCandidate, TMD750_PANEL_PID};
use kenwood_transport::TransportError;

use super::{Connection, EmulatedRadio, Port};
use crate::error::EmuError;

/// Name of the operation panel's USB port.
const PANEL_USB_PATH: &str = "tmd750-emu/panel-usb";

/// A computer with an [`EmulatedRadio`] at its USB port, which is paired with
/// the radio, too.
///
/// This is a [`ControlHost`]. `kenwood_tmd750::TmD750::find_with` finds the
/// radio at the USB port, which is listed while the radio runs and has finished
/// its start.
///
/// Every [`Endpoint::Bluetooth`] is this radio, whatever its address, for
/// `kenwood_tmd750::TmD750::with_host`:
///
/// ```no_run
/// use kenwood_tmd750::TmD750;
/// use kenwood_tmd750::transport::Endpoint;
/// use tmd750_emu::radio::EmulatedRadio;
///
/// # async fn example(emulated: EmulatedRadio) -> Result<(), Box<dyn std::error::Error>> {
/// let paired = Endpoint::Bluetooth {
///     address: "00:11:22:33:44:55".parse()?,
///     channel: None,
/// };
/// let mut radio = TmD750::with_host(emulated.host(), paired);
/// println!("{}", radio.read_status().await?);
/// # Ok(())
/// # }
/// ```
///
/// The emulated radio has no serial number, by which `TmD750` knows two ports
/// of one radio. So the calls that need a second port, such as `run_terminal`,
/// fail with this host. A `ControlHost` of your own can wrap this one and
/// answer the command `AE`, such as with `AE A1234567,K01`.
#[derive(Debug, Clone)]
pub struct EmulatedHost {
    radio: EmulatedRadio,
}

impl EmulatedHost {
    pub(super) const fn new(radio: EmulatedRadio) -> Self {
        Self { radio }
    }

    /// Open `port`. A radio that is starting has none, which is the error `absent`.
    fn connect(&self, port: Port, absent: io::ErrorKind) -> io::Result<Connection> {
        let connection = self.radio.open(port).map_err(refused)?;
        connection.ok_or_else(|| absent.into())
    }

    /// Open the port at `endpoint`, or connect to the radio over Bluetooth.
    fn connect_to(&self, endpoint: &Endpoint) -> Result<Connection, TransportError> {
        match endpoint {
            Endpoint::Serial(port) => {
                let absent = io::ErrorKind::NotFound;
                let connection = if port.path == PANEL_USB_PATH {
                    self.connect(Port::PanelUsb, absent)
                } else {
                    Err(absent.into())
                };
                connection.map_err(|source| TransportError::Open {
                    path: port.path.clone(),
                    source,
                })
            }
            Endpoint::Bluetooth { .. } => self
                .connect(Port::Bluetooth, io::ErrorKind::HostUnreachable)
                .map_err(TransportError::RfcommConnect),
        }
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

    /// Open the panel's USB port, or connect over Bluetooth. The radio takes any
    /// speed.
    ///
    /// # Errors
    /// Returns [`TransportError::Open`] for a port and
    /// [`TransportError::RfcommConnect`] over Bluetooth. The kind of the error is
    /// [`io::ErrorKind::ResourceBusy`] when there is a connection already. While
    /// the radio starts it is [`io::ErrorKind::NotFound`] for the port, as for
    /// every other port, and [`io::ErrorKind::HostUnreachable`] over Bluetooth.
    fn open(
        &mut self,
        endpoint: &Endpoint,
        _baud: NonZeroU32,
    ) -> impl Future<Output = Result<Connection, TransportError>> + Send {
        std::future::ready(self.connect_to(endpoint))
    }

    fn now(&self) -> Duration {
        self.radio.uptime()
    }
}
