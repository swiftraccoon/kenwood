//! Gives the PF1 key on the front of the radio the function "Screen Capture".
//!
//! ```text
//! cargo run -p kenwood-thd75 --example pf_screen_capture -- [PORT]
//! ```
//!
//! Menu 940 does not offer this function for a key on the front, so the program
//! writes it into the memory. The radio shows `PROG MCP` and then restarts its
//! USB connection; Ctrl-C ends that after the page. Without PORT the program
//! uses the one TH-D75 that is connected over USB.
//!
//! To test the key, press it and look for a new `.bmp` file in
//! `/KENWOOD/TH-D75/CAPTURE/` on the microSD card. Menu 940 sets the key back.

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

use cli_console::signals::EndSignals;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::PcOutputInterface;
use kenwood_thd75::{Radio, WritableMcpPage};

mod common;
use common::until_signal;

/// Page of the PF keys: PF1 and PF2 on the front, then PF1 to PF3 of the
/// microphone, one byte each from `0x107A` on.
const PF_KEY_PAGE: u16 = 0x10;
/// Place of the front PF1 key in the page.
const FRONT_PF1: usize = 0x7A;
/// Number of the function "Screen Capture".
const SCREEN_CAPTURE: u8 = 0x1F;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let port = match std::env::args().nth(1) {
        Some(port) => port,
        None => SerialEndpoint::unique(SerialTransport::discover_usb()?, PcOutputInterface::Usb)?
            .ok_or("No TH-D75 USB port found. Connect the radio or specify a port.")?
            .path()
            .to_owned(),
    };

    println!("Connecting to {port} ...");
    let transport = SerialTransport::open(&port)?;
    let mut radio = Radio::new(transport);

    println!("Writing front-panel PF1 (MCP 0x107A) = 0x{SCREEN_CAPTURE:02X} ...");
    println!("Radio will show 'PROG MCP'; the USB connection resets on exit.\n");

    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let mut signals = EndSignals::with_hangup()?;
    let page = [WritableMcpPage::new(PF_KEY_PAGE)?];
    until_signal(&stop, signals.recv(), async {
        let mut previous = 0_u8;
        let _written = radio
            .modify_memory_pages(&page, |_, bytes| {
                previous = bytes[FRONT_PF1];
                bytes[FRONT_PF1] = SCREEN_CAPTURE;
            })
            .await?;
        // Not after `until_signal`: a signal that comes now makes that an error.
        println!("front PF1: 0x{previous:02X} -> 0x{SCREEN_CAPTURE:02X}");
        Ok(())
    })
    .await?;

    println!();
    println!("Now, on the radio:");
    println!("  1. Press the front-panel [PF1] key.");
    println!("  2. Check /KENWOOD/TH-D75/CAPTURE/ on the microSD for a new .bmp.");
    println!("  3. Restore PF1 via Menu 940 when done.");

    Ok(())
}
