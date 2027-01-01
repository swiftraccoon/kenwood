//! Prints the state of a radio over Bluetooth. It changes nothing.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example bluetooth -- [DEVICE]
//! ```
//!
//! Pair the radio with the computer first (Menu 934).
//!
//! | System | DEVICE | Default |
//! | --- | --- | --- |
//! | macOS | name or address of a paired radio | `TH-D75` |
//! | Linux | address of a paired radio, or an RFCOMM port | `/dev/rfcomm0` |
//! | Windows | COM port of the radio, such as `COM5` | none |
//!
//! On macOS do not use `/dev/cu.TH-D75`. Apple's serial driver for Bluetooth
//! loses data from this radio.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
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

use kenwood_thd75::types::Band;
use kenwood_thd75::{FirmwareProfile, Radio};
use kenwood_transport::Transport;

#[cfg(target_os = "linux")]
const DEFAULT_BT_PORT: Option<&str> = Some("/dev/rfcomm0");

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const DEFAULT_BT_PORT: Option<&str> = None;

#[cfg(target_os = "macos")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use kenwood_thd75::transport::BluetoothTransport;

    let device_identifier = std::env::args().nth(1);
    println!(
        "Connecting via native Bluetooth RFCOMM to {}...",
        device_identifier.as_deref().unwrap_or("TH-D75")
    );
    println!("(Radio must be paired via Menu 934 first.)\n");

    let transport = BluetoothTransport::open(device_identifier.as_deref())?;
    inspect_radio(transport).await
}

#[cfg(not(target_os = "macos"))]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use kenwood_thd75::transport::SerialTransport;

    let port = std::env::args()
        .nth(1)
        .or_else(|| DEFAULT_BT_PORT.map(str::to_owned))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "pass the Bluetooth serial port, for example COM5",
            )
        })?;

    #[cfg(target_os = "linux")]
    if let Ok(address) = port.parse() {
        let transport = kenwood_thd75::EitherTransport::connect_rfcomm(address).await?;
        return inspect_radio(transport).await;
    }
    println!("Connecting via Bluetooth SPP on {port}...");
    let transport = SerialTransport::open_bluetooth(&port)?;
    inspect_radio(transport).await
}

async fn inspect_radio<T: Transport>(transport: T) -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = Radio::new(transport);

    let info = radio.identify().await?;
    println!("Model:    {}", info.model);

    let fw = radio.get_firmware_version().await?;
    println!("Firmware: {fw}");
    let firmware_profile = FirmwareProfile::from_identity(&fw);

    let serial_information = radio.get_serial_information().await?;
    println!("Serial:   {}", serial_information.serial_number());
    println!("Model code: {}", serial_information.model_code());

    let tnc = radio.get_tnc_mode().await?;
    println!("TNC mode: {} ({})", tnc.mode, tnc.data_band);

    if firmware_profile.supports_bare_gateway() {
        let gateway = radio.read_gateway().await?;
        println!("DV Gateway: {gateway}");
    } else {
        println!("DV Gateway: not readable with this firmware");
    }

    let gps_settings = radio.get_gps_settings().await?;
    println!(
        "GPS: {} (PC output {})",
        if gps_settings.enabled() { "ON" } else { "OFF" },
        if gps_settings.pc_output() {
            "ON"
        } else {
            "OFF"
        }
    );

    for band in [Band::A, Band::B] {
        let freq = radio.get_frequency(band).await?;
        let mode = radio.get_operating_mode(band).await?;
        println!("Band {band}: {freq} {mode}");
    }

    let bt_on = radio.get_bluetooth().await?;
    println!("\nBluetooth: {}", if bt_on { "ON" } else { "OFF" });

    radio.disconnect().await?;
    println!("Disconnected.");
    Ok(())
}
