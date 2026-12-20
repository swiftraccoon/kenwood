//! Print what the radio is doing now: the frequency, mode, channel and signal of
//! both bands, the TNC, VOX, DV Gateway, GPS and Bluetooth.
//!
//! Finds the radio on USB. It stays in operation, and nothing is changed.
//!
//! Run: `cargo run -p kenwood-tmd750 --example status`
//!
//! Pass a port when there is more than one radio:
//! `cargo run -p kenwood-tmd750 --example status -- /dev/cu.usbmodem101`

// Dev-dependencies visible to every kenwood-tmd750 example target but unused
// here, acknowledged so `unused_crate_dependencies` stays silent.
use ax25_codec as _;
use checked_newtype as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::UsbRadio;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = match std::env::args().nth(1) {
        Some(port) => UsbRadio::at(&port)?,
        None => UsbRadio::find()?,
    };
    println!("{}", radio.read_status().await?);
    Ok(())
}
