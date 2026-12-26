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

use std::fmt::Display;

use kenwood_tmd750::memory::ChannelsError;
use kenwood_tmd750::{Channels, Configuration, D750File};

/// Print a line for each channel and return how many there are. In place of a
/// channel that cannot be read, the line says what is wrong with it.
fn list(channels: impl Iterator<Item = Result<impl Display, ChannelsError>>) -> usize {
    let mut listed = 0;
    for channel in channels {
        match channel {
            Ok(channel) => println!("{channel}"),
            Err(error) => println!("{error}"),
        }
        listed += 1;
    }
    listed
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("pass the .d750 file path as the first argument")?;
    let file = D750File::from_bytes(&std::fs::read(&path)?)?;
    let memory = Configuration::from_d750(&file)?;
    println!("{path}: {}", memory.identity());
    let channels = Channels::read(&memory)?;
    let programmed = list(channels.programmed());
    println!("{programmed} programmed channels");
    let _six = list(channels.call_channels());
    let _ten = list(channels.weather_channels());
    Ok(())
}
