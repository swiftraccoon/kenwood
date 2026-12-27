//! List the channels that a `.d750` file holds: first the memory channels, then
//! the six CALL channels and the ten weather channels. No radio is opened.
//!
//! Run: `cargo run -p kenwood-tmd750 --example d750_channels -- radio.d750`

mod unused; // Leave this out of a program of your own.

use std::fmt::Display;

use kenwood_tmd750::memory::ChannelsError;
use kenwood_tmd750::{Channels, Configuration, D750File};

/// Print a line for each channel. In place of a channel that cannot be read, the line
/// says what is wrong with it.
fn list(channels: impl Iterator<Item = Result<impl Display, ChannelsError>>) {
    for channel in channels {
        match channel {
            Ok(channel) => println!("{channel}"),
            Err(error) => println!("{error}"),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("name a .d750 file")?;
    let file = D750File::from_bytes(&std::fs::read(&path)?)?;
    let memory = Configuration::from_d750(&file)?;
    println!("{path}: {}", memory.identity());
    let channels = Channels::read(&memory)?;
    list(channels.programmed());
    list(channels.call_channels());
    list(channels.weather_channels());
    Ok(())
}
