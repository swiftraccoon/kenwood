//! An open connection to the radio: a serial port or, on macOS, native
//! Bluetooth.

use std::num::NonZeroU32;

use kenwood_tmd750::transport::RadioPort;
use kenwood_transport::{Transport, TransportError};

/// An open connection over one of the two.
pub(crate) enum Connection {
    Serial(RadioPort),
    #[cfg(target_os = "macos")]
    NativeBluetooth(kenwood_transport::bluetooth::BluetoothTransport),
}

impl Transport for Connection {
    fn uses_bluetooth(&self) -> bool {
        match self {
            Self::Serial(transport) => transport.uses_bluetooth(),
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.uses_bluetooth(),
        }
    }

    fn uses_usb_serial(&self) -> bool {
        match self {
            Self::Serial(transport) => transport.uses_usb_serial(),
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.uses_usb_serial(),
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        match self {
            Self::Serial(transport) => transport.write(bytes).await,
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.write(bytes).await,
        }
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        match self {
            Self::Serial(transport) => transport.read(bytes).await,
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.read(bytes).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        match self {
            Self::Serial(transport) => transport.close().await,
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.close().await,
        }
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        match self {
            Self::Serial(transport) => transport.set_baud_rate(baud),
            #[cfg(target_os = "macos")]
            Self::NativeBluetooth(transport) => transport.set_baud_rate(baud),
        }
    }
}
