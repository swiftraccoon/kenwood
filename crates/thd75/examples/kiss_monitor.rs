//! Prints the packets that the radio hears on Band A, and the position in an
//! APRS report.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example kiss_monitor -- [PORT]
//! ```
//!
//! Set Menu 983 to USB first. Without PORT the program uses the one TH-D75 that
//! is connected over USB. It switches the radio to KISS mode and transmits
//! nothing. Press Ctrl+C to stop; this ends KISS mode.

// `unused_crate_dependencies` wants a use of every dependency.
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use aprs_station::{AprsStation, StationConfig, StationEvent};
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{PcOutputInterface, TncDataBand};
use kenwood_thd75::{KissSession, Radio};
use kenwood_transport::Transport;
use kiss_link::KissLinkError;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let transport = match std::env::args().nth(1) {
        Some(port) => SerialTransport::open(&port)?,
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .open(SerialTransport::DEFAULT_BAUD)?,
    };

    // This also ends a KISS mode that another program has left on.
    let radio = Radio::connect_with_tnc_exit(transport).await?;
    let kiss = radio.enter_kiss(TncDataBand::A).await?;
    // A station without a callsign only receives.
    let mut station = AprsStation::new(kiss, StationConfig::default());
    println!("Listening on Band A. Press Ctrl+C to stop.\n");

    tokio::select! {
        failed = print_packets(&mut station) => failed?,
        stopped = tokio::signal::ctrl_c() => stopped?,
    }
    let radio = station.into_port().exit().await?;
    radio.disconnect().await?;
    Ok(())
}

/// Prints what the radio hears until the connection fails.
async fn print_packets(
    station: &mut AprsStation<KissSession<impl Transport + 'static>>,
) -> Result<(), KissLinkError> {
    loop {
        match station.next_event().await? {
            StationEvent::PacketReceived { packet, data } => {
                println!("{packet}");
                if let Ok(data) = data
                    && let Some(report) = data.position_report()
                {
                    println!(
                        "       position {}, symbol {}{}",
                        report.position(),
                        report.symbol().table_char(),
                        report.symbol().code_char(),
                    );
                }
            }
            StationEvent::NoPacket(other) => println!("{other}"),
            _ => {}
        }
    }
}
