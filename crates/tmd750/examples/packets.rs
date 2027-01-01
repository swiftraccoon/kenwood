//! Print every packet that the radio hears on band A, until Ctrl-C.
//!
//! Tune band A before, to 144.390 MHz in FM for example, and have it on the
//! display. The packets come at the port that Menu 984 names, so that port has
//! to be connected to this computer. Nothing is transmitted.
//!
//! Run: `cargo run -p kenwood-tmd750 --example packets`

mod unused; // Leave this out of a program of your own.

use std::pin::pin;

use kenwood_tmd750::{Band, TmD750};
use kiss_link::Received;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut kiss = TmD750::find()?.enter_kiss(Band::A).await?;
    let mut stop = pin!(tokio::signal::ctrl_c());
    loop {
        tokio::select! {
            _signal = &mut stop => break,
            received = kiss.receive() => {
                if let Received::Packet(packet) = received? {
                    println!("{packet}");
                }
            }
        }
    }
    // The radio stays a packet modem without this.
    kiss.exit().await?.close().await?;
    Ok(())
}
