//! Prints the programmed memory channels from 0 to 999.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example channel_dump -- [--names] [PORT]
//! ```
//!
//! `--names` also prints the names of the channels. No CAT command reads them,
//! so the radio enters programming mode: it shows `PROG MCP` and then restarts
//! its USB connection. Without PORT the program uses the one TH-D75 that is
//! connected over USB.

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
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
use kenwood_thd75::types::{PcOutputInterface, RegularChannel};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let read_names = args.iter().any(|a| a == "--names");
    let port = match args.iter().find(|a| !a.starts_with('-')) {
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
    println!("Connected to: {}\n", info.model);

    println!("Reading channels via CAT...\n");
    let mut populated = Vec::new();

    for channel in RegularChannel::all() {
        match radio.get_regular_channel_record(channel).await {
            Ok(data) if data.channel.receive_frequency.as_hz() > 0 => {
                println!(
                    "CH {:03}: {} {} shift={} step={:?} transmit={} lockout={}",
                    channel,
                    data.channel.receive_frequency,
                    data.channel.ur_call.as_str(),
                    u8::from(data.channel.shift),
                    data.channel.receive_step,
                    data.transmit_value(),
                    data.scan_lockout,
                );
                populated.push(channel);
            }
            Ok(_) => {} // empty channel
            Err(e) => {
                eprintln!("CH {channel:03}: error: {e}");
            }
        }
    }

    println!("\n{} channels programmed.", populated.len());

    if read_names {
        println!("\nEntering programming mode to read channel names...");
        println!("(USB will reset and the library will restore CAT before returning)\n");

        let names = radio.read_channel_names().await?;
        for (channel, name) in RegularChannel::all().zip(&names) {
            if !name.is_empty() {
                println!("CH {channel:03}: {name}");
            }
        }
        println!("\nDone. CAT was restored after the radio reset USB.");
    } else {
        radio.disconnect().await?;
        println!("Disconnected.");
    }

    Ok(())
}
