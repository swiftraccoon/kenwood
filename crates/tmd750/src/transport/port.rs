//! Opening a connection to the radio.

use std::io;
use std::num::NonZeroU32;

#[cfg(all(feature = "bluetooth", target_os = "linux"))]
use kenwood_transport::bluetooth::RfcommTransport as Paired;
use kenwood_transport::bluetooth::{BluetoothAddress, RfcommChannel};
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
use kenwood_transport::bluetooth::{
    BluetoothDeviceSelector, BluetoothOpenCancellation, BluetoothService,
    BluetoothTransport as Paired, PairedBluetoothDevice,
};
use kenwood_transport::serial::{FlowControl, LineState, SerialOptions, SerialTransport};
use kenwood_transport::{Transport, TransportError};

use super::{Endpoint, Interface};

/// An open connection to the radio, over USB or Bluetooth.
///
/// A serial port gets the settings that the radio needs: flow control with RTS
/// and CTS, and DTR and RTS switched on. [`TmD750`](crate::TmD750) opens every
/// connection as this type.
///
/// [`Transport::reopen`] returns [`TransportError::ReopenUnsupported`]: when a
/// port comes back, another device can have its path. Open it anew, and
/// [identify](crate::Radio::identify) the radio again.
#[derive(Debug)]
pub struct RadioPort {
    link: Link,
    /// Where it leads, if that is known.
    interface: Option<Interface>,
}

/// What carries the bytes.
#[derive(Debug)]
enum Link {
    Serial(SerialTransport),
    #[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux")))]
    Paired(Paired),
}

impl RadioPort {
    /// Open the serial port at `path`, one of the radio's USB ports.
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
            link: Link::Serial(SerialTransport::open(path, serial_options(baud))?),
            interface: None,
        })
    }

    /// Open the port or the paired radio at `endpoint`. `baud` is the speed of a
    /// serial port; a paired radio has none.
    ///
    /// Opening over Bluetooth can take more than 20 seconds. It blocks a thread of
    /// its own on macOS and Windows, and no other task waits for it. It sends
    /// nothing to the radio. When the future is dropped, a connection that is still
    /// made is closed again.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] for a serial port, as [`Self::open`] does,
    /// and the errors of `BluetoothTransport::open` on macOS and of
    /// `RfcommTransport::connect` on Linux for a paired radio. Without the feature
    /// `bluetooth`, and on other systems, a paired radio is
    /// [`TransportError::BluetoothUnsupported`].
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime, and in one that was built without I/O or
    /// time.
    pub async fn connect(endpoint: &Endpoint, baud: NonZeroU32) -> Result<Self, TransportError> {
        let link = match endpoint {
            Endpoint::Serial(port) if endpoint.uses_bluetooth() => {
                let path = port.path.clone();
                let open = move || SerialTransport::open(&path, serial_options(baud));
                Link::Serial(on_a_thread(open).await?)
            }
            Endpoint::Serial(port) => {
                Link::Serial(SerialTransport::open(&port.path, serial_options(baud))?)
            }
            // On the heap, because the future of every call holds this one, and on
            // Linux it is large.
            Endpoint::Bluetooth { address, channel } => {
                Box::pin(open_paired(address, *channel)).await?
            }
        };
        Ok(Self {
            link,
            interface: endpoint.interface(),
        })
    }
}

/// Run `open`, which blocks, on a thread of its own.
async fn on_a_thread<T: Send + 'static>(
    open: impl FnOnce() -> Result<T, TransportError> + Send + 'static,
) -> Result<T, TransportError> {
    let opened = tokio::task::spawn_blocking(open).await;
    opened.unwrap_or_else(|ended| Err(TransportError::Disconnected(io::Error::other(ended))))
}

/// Run `work`, which blocks, on a thread of its own. When this is dropped, the
/// work is cancelled.
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
async fn while_awaited<T: Send + 'static>(
    work: impl FnOnce(&BluetoothOpenCancellation) -> Result<T, TransportError> + Send + 'static,
) -> Result<T, TransportError> {
    /// Cancels the work when nobody waits for it any more.
    struct WhenDropped(BluetoothOpenCancellation);

    impl Drop for WhenDropped {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }

    let cancellation = BluetoothOpenCancellation::new();
    let _cancelled_with_this = WhenDropped(cancellation.clone());
    on_a_thread(move || work(&cancellation)).await
}

/// The devices that are paired with this Mac. This can take more than 20
/// seconds.
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
pub(crate) async fn paired_devices() -> Result<Vec<PairedBluetoothDevice>, TransportError> {
    while_awaited(|cancellation| {
        let program =
            std::env::current_exe().map_err(|source| TransportError::BluetoothHelper {
                context: "locating the program".to_owned(),
                source,
            })?;
        Paired::paired_devices_with_helper_executable_cancellable(program, cancellation)
    })
    .await
}

/// Connect to a paired radio. When this is dropped, the opening ends.
#[cfg(all(feature = "bluetooth", target_os = "macos"))]
async fn open_paired(
    address: &BluetoothAddress,
    channel: Option<RfcommChannel>,
) -> Result<Link, TransportError> {
    let radio = BluetoothDeviceSelector::Address(address.clone());
    let service = channel.map_or(BluetoothService::SerialPort, BluetoothService::FixedChannel);
    let open = move |cancellation: &_| Paired::open(&radio, service, cancellation);
    Ok(Link::Paired(while_awaited(open).await?))
}

/// Connect to a paired radio. When this is dropped, the opening ends.
#[cfg(all(feature = "bluetooth", target_os = "linux"))]
async fn open_paired(
    address: &BluetoothAddress,
    channel: Option<RfcommChannel>,
) -> Result<Link, TransportError> {
    let channel = match channel {
        Some(channel) => channel,
        None => Paired::serial_port_channel(address).await?,
    };
    let paired = Paired::connect(address.clone(), channel).await?;
    Ok(Link::Paired(paired))
}

/// There is no Bluetooth in this program.
#[cfg(not(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux"))))]
fn open_paired(
    _address: &BluetoothAddress,
    _channel: Option<RfcommChannel>,
) -> impl Future<Output = Result<Link, TransportError>> {
    std::future::ready(Err(TransportError::BluetoothUnsupported))
}

impl Transport for RadioPort {
    fn uses_bluetooth(&self) -> bool {
        self.interface == Some(Interface::Bluetooth)
    }

    fn uses_usb_serial(&self) -> bool {
        self.interface.is_some() && !self.uses_bluetooth()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        match &mut self.link {
            Link::Serial(port) => port.write(data).await,
            #[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux")))]
            Link::Paired(radio) => radio.write(data).await,
        }
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        match &mut self.link {
            Link::Serial(port) => port.read(buffer).await,
            #[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux")))]
            Link::Paired(radio) => radio.read(buffer).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        match &mut self.link {
            Link::Serial(port) => port.close().await,
            #[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux")))]
            Link::Paired(radio) => radio.close().await,
        }
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        match &mut self.link {
            Link::Serial(port) => port.set_baud_rate(baud),
            #[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux")))]
            Link::Paired(radio) => radio.set_baud_rate(baud),
        }
    }
}

/// The settings that the radio needs.
const fn serial_options(baud: NonZeroU32) -> SerialOptions {
    SerialOptions {
        baud,
        flow_control: FlowControl::Hardware,
        dtr: LineState::Assert,
        rts: LineState::Assert,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{DEFAULT_BAUD, SerialCandidate};

    #[test]
    fn hardware_serial_settings_are_pinned() {
        let options = serial_options(DEFAULT_BAUD);
        assert_eq!(DEFAULT_BAUD.get(), 9600);
        assert_eq!(options.baud, DEFAULT_BAUD);
        assert!(matches!(options.flow_control, FlowControl::Hardware));
        assert!(matches!(options.dtr, LineState::Assert));
        assert!(matches!(options.rts, LineState::Assert));
    }

    #[test]
    fn open_without_a_runtime_is_a_typed_error() {
        let result = RadioPort::open("/dev/tmd750-test", DEFAULT_BAUD);
        assert!(
            matches!(result, Err(TransportError::Open { .. })),
            "{result:?}"
        );
    }

    /// On another thread, the error of the system is the same.
    #[tokio::test]
    async fn a_port_that_is_not_there_does_not_open() {
        for vid in [None, Some(crate::transport::KENWOOD_VID)] {
            let port = Endpoint::from(SerialCandidate {
                path: "/dev/tmd750-test".to_owned(),
                vid,
                pid: vid.map(|_| crate::transport::TMD750_MAIN_PID),
            });
            let result = RadioPort::connect(&port, DEFAULT_BAUD).await;
            assert!(
                matches!(&result, Err(TransportError::Open { path, .. }) if path == port.name()),
                "{result:?}"
            );
        }
    }

    #[cfg(not(all(feature = "bluetooth", any(target_os = "macos", target_os = "linux"))))]
    #[tokio::test]
    async fn a_program_without_bluetooth_says_so() -> Result<(), Box<dyn std::error::Error>> {
        let radio = Endpoint::Bluetooth {
            address: "00:11:22:33:44:55".parse()?,
            channel: None,
        };
        let result = RadioPort::connect(&radio, DEFAULT_BAUD).await;
        assert!(
            matches!(result, Err(TransportError::BluetoothUnsupported)),
            "{result:?}"
        );
        Ok(())
    }
}
