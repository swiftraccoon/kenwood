//! Recalls a memory channel on one band and prints its frequency.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example tune -- --band a|b --channel N [PORT]
//! ```
//!
//! If the band is not in memory mode, the program changes it to memory mode.
//! Without PORT it uses the one TH-D75 that is connected over USB. PORT starts
//! with `/dev/` or `COM`.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_thd75::Radio;
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{Band, PcOutputInterface, RegularChannel};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    let band_str = args
        .iter()
        .position(|a| a == "--band")
        .and_then(|i| args.get(i + 1));
    let band = match band_str.map(|s| s.to_lowercase()) {
        Some(ref s) if s == "a" || s == "0" => Band::A,
        Some(ref s) if s == "b" || s == "1" => Band::B,
        Some(ref other) => {
            eprintln!("Unknown band: {other} (use 'a' or 'b')");
            std::process::exit(1);
        }
        None => {
            eprintln!("Usage: tune --band <a|b> --channel <num> [port]");
            std::process::exit(1);
        }
    };

    let channel: RegularChannel = args
        .iter()
        .position(|a| a == "--channel")
        .and_then(|i| args.get(i + 1))
        .ok_or("missing --channel <num>")?
        .parse()?;

    let port = match args
        .iter()
        .find(|a| a.starts_with("/dev/") || a.starts_with("COM"))
    {
        Some(port) => port.clone(),
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };

    println!("Connecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(transport);

    let info = radio.identify().await?;
    println!("Connected to: {}", info.model);

    println!("Tuning band {band} to channel {channel}...");
    radio.tune_channel(band, channel).await?;
    println!("Done.");

    let readback = radio.get_frequency(band).await?;
    println!("Band {band} now on: {} Hz", readback.as_hz());

    radio.disconnect().await?;
    println!("Disconnected.");
    Ok(())
}
