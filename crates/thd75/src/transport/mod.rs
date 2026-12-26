//! The connections to the radio, over USB and Bluetooth.
//!
//! - [`SerialTransport`]: a serial port, over USB on every system and over
//!   Bluetooth on Windows and Linux.
//! - `BluetoothTransport`: Bluetooth on macOS. Do not use the serial port that
//!   macOS makes for a paired radio, because it loses data.
//! - `EitherTransport::connect_rfcomm`: Bluetooth on Linux, by the address of
//!   the radio.
//! - [`EitherTransport`]: any of these in one type.
//!
//! [`SerialEndpoint`] is a port that is not open yet. The Operating Tips of
//! Kenwood describe the connections in [sections 5.12 and
//! 5.13][operating-tips].
//!
//! [operating-tips]: https://www.kenwood.com/i/products/info/amateur/pdf/TH-D75AE_IDM.pdf

#[cfg(target_os = "macos")]
pub use bluetooth::BluetoothTransport;
pub use either::EitherTransport;
pub use endpoint::{SerialEndpoint, SerialSelectionError};
pub use serial::SerialTransport;

#[cfg(target_os = "macos")]
pub mod bluetooth;
pub mod either;
mod endpoint;
pub mod serial;
