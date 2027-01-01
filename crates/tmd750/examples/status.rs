//! Print what the radio is doing now: the frequency, mode, channel and signal
//! of both bands, the TNC, VOX, DV Gateway, GPS, Bluetooth and microSD card.
//!
//! The radio stays in operation, and nothing is changed.
//!
//! Run: `cargo run -p kenwood-tmd750 --example status`
//!
//! Pass a port when there is more than one radio:
//! `cargo run -p kenwood-tmd750 --example status -- /dev/cu.usbmodem101`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = match std::env::args().nth(1) {
        Some(port) => TmD750::at(&port)?,
        None => TmD750::find()?,
    };
    println!("{}", radio.read_status().await?);
    Ok(())
}
