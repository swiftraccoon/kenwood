//! Print where the radio is, by its GPS receiver.
//!
//! For a moment the radio sends the data of its receiver to the computer, and
//! then everything is as before. Ctrl-C ends the program in order.
//!
//! Run: `cargo run -p kenwood-tmd750 --example position`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    // If the program is killed here, the radio goes on sending.
    radio.stop_when(tokio::signal::ctrl_c());
    match radio.read_position().await? {
        Some(fix) => println!("{fix}"),
        None => println!("the receiver has no fix yet"),
    }
    Ok(())
}
