//! Changes the squelch with a CAT command and a channel name in the memory.
//!
//! **This gives memory channel 0 the name `EXAMPLE` for good.** Note its
//! present name first. The squelch of Band A moves by one step and is set back.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example write_settings -- [PORT]
//! ```
//!
//! To write the name, the radio enters programming mode: it shows `PROG MCP`
//! and then restarts its USB connection. Without PORT the program uses the one
//! TH-D75 that is connected over USB. Ctrl-C ends it after the squelch is set
//! back, and programming mode after the page.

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

use cli_console::aprintln;
use cli_console::signals::EndSignals;
use kenwood_thd75::Radio;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{Band, ChannelDisplayName, PcOutputInterface, RegularChannel};

mod common;
use common::until_signal;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let port = match std::env::args().nth(1) {
        Some(port) => port,
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };

    println!("=== Part 1: CAT writes ===\n");
    println!("Connecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(transport);

    let info = radio.identify().await?;
    println!("Connected to: {}\n", info.model);

    let band = Band::A;
    let original_squelch = radio.get_squelch(band).await?;
    println!("Band A squelch: {}", original_squelch.as_raw());

    let test_val = if original_squelch.as_raw() >= 3 {
        original_squelch.as_raw() - 1
    } else {
        original_squelch.as_raw() + 1
    };
    let test_squelch = kenwood_thd75::types::SquelchLevel::new(test_val)?;
    // From here on a signal waits until the squelch is set back. `println!`
    // would panic after SIGHUP, because the terminal is gone.
    let mut signals = EndSignals::with_hangup()?;
    aprintln!("Setting squelch to {}...", test_squelch.as_raw());
    radio.set_squelch(band, test_squelch).await?;

    let readback = radio.get_squelch(band).await?;
    aprintln!("Squelch readback: {}", readback.as_raw());

    aprintln!("Restoring squelch to {original_squelch}...");
    radio.set_squelch(band, original_squelch).await?;
    println!("Restored.\n");

    let vox = radio.get_vox().await?;
    println!("VOX: {}", if vox { "ON" } else { "OFF" });

    radio.disconnect().await?;
    println!("Disconnected from CAT session.\n");

    println!("=== Part 2: a write in programming mode ===\n");
    println!("Reconnecting to {port}...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(transport);

    println!("WARNING: overwriting the name of channel 0 with 'EXAMPLE'.");
    println!("(The radio will show 'PROG MCP' for a few seconds.)\n");
    let name = ChannelDisplayName::new("EXAMPLE")?;
    let channel = RegularChannel::new(0)?;
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    until_signal(&stop, signals.recv(), async {
        radio.write_channel_name(channel, &name).await?;
        // Not after `until_signal`: a signal that comes now makes that an error.
        println!("Channel name written.");
        Ok(())
    })
    .await?;

    println!("The radio has restarted its USB connection and answers commands again.");
    println!("Restore channel 0's original name manually when finished.");
    println!("\nTo verify: reconnect and run `cargo run --example channel_dump -- --names`");

    Ok(())
}
