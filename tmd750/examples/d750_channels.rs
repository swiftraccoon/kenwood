//! List the channels that a `.d750` file holds: first the memory channels, then
//! the six CALL channels and the ten weather channels. No radio is opened.
//!
//! Run: `cargo run -p kenwood-tmd750 --example d750_channels -- radio.d750`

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
use tokio as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::{Channels, Configuration, D750File};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("pass the .d750 file path as the first argument")?;
    let file = D750File::from_bytes(&std::fs::read(&path)?)?;
    let memory = Configuration::from_d750(&file)?;
    println!("{path}: {}", memory.identity());
    let channels = Channels::read(&memory)?;
    let mut programmed = 0usize;
    for entry in channels.programmed() {
        println!("{}", entry?);
        programmed += 1;
    }
    println!("{programmed} programmed channels");
    for entry in channels.call_channels() {
        println!("{}", entry?);
    }
    for entry in channels.weather_channels() {
        println!("{}", entry?);
    }
    Ok(())
}
