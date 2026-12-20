//! Print every change of frequency, mode, channel, signal and the rest of the
//! radio's status as it happens.
//!
//! Finds the radio on USB. It stays in operation, and nothing is changed. When the
//! radio is turned off, the program waits until it is back. Ctrl-C ends it.
//!
//! Run: `cargo run -p kenwood-tmd750 --example watch`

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

use std::time::Duration;

use kenwood_tmd750::UsbRadio;

/// Print the status and then every change, until the connection is lost.
async fn watch() -> Result<(), Box<dyn std::error::Error>> {
    let mut live = UsbRadio::find()?.watch().await?;
    println!("{}", live.status());
    while let Some(event) = live.next().await {
        match event {
            Ok(event) => println!("{event}"),
            Err(error) => eprintln!("{error}"),
        }
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ! {
    loop {
        if let Err(error) = watch().await {
            eprintln!("{error}");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
