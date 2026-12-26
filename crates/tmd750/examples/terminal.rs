//! Make the radio a D-STAR modem until Ctrl-C, and show what the modem says it is.
//!
//! Finds the radio on USB. Both of its USB ports have to be connected: one becomes
//! the modem, and the other one goes on taking commands. The radio starts again
//! when the mode is turned on, and when it is turned off.
//!
//! Name two new files, for what the radio holds before each of the two:
//! `cargo run -p kenwood-tmd750 --example terminal -- before.d750 between.d750`

// Dev-dependencies visible to every kenwood-tmd750 example target but unused
// here, acknowledged so `unused_crate_dependencies` stays silent.
use ax25_codec as _;
use checked_newtype as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use std::time::Duration;

use kenwood_tmd750::UsbRadio;
use kenwood_transport::Transport;
use mmdvm::probe::probe_version;

/// Use the modem until Ctrl-C. A program for D-STAR makes its calls here.
async fn work(
    radio: &mut UsbRadio,
    mut modem: impl Transport,
) -> Result<(), Box<dyn std::error::Error>> {
    let version = probe_version(&mut modem, Duration::from_secs(2)).await?;
    println!("The modem is {}.", version.description());
    println!("{} goes on taking commands:", radio.port());
    println!("{}", radio.read_status().await?);
    println!("Press Ctrl-C to end this.");
    radio.stop_handle().stopped().await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files = std::env::args().skip(1);
    let (Some(before), Some(between)) = (files.next(), files.next()) else {
        return Err("name two new files".into());
    };
    let mut radio = UsbRadio::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let (modem, report) = radio.start_terminal(before).await?;
    println!("{report}");
    let worked = work(&mut radio, modem).await;

    // However that ended, the radio goes back to what it was.
    let report = radio.change_settings(between, report.undo()).await?;
    println!("{report}");
    worked
}
