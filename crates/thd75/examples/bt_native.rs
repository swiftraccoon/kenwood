//! Opens the paired radio `TH-D75` over Bluetooth three times and prints its
//! model each time. Runs on macOS only.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example bt_native
//! ```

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

// Only the macOS `main` uses these.
#[cfg(not(target_os = "macos"))]
use {kenwood_thd75 as _, tokio as _};

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use kenwood_thd75::BluetoothTransport;
    use kenwood_thd75::Radio;

    for i in 1..=3 {
        println!("=== Attempt {i} ===");
        match BluetoothTransport::open(None) {
            Ok(transport) => {
                println!("  transport opened");
                let mut radio = Radio::new(transport);
                match radio.identify().await {
                    Ok(info) => println!("  identify: {}", info.model),
                    Err(e) => println!("  identify failed: {e}"),
                }
                radio.disconnect().await?;
                println!("  disconnected");
            }
            Err(e) => println!("  open failed: {e}"),
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS only");
}
