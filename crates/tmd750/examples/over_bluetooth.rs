//! Print what a radio is doing that is paired with this computer, over
//! Bluetooth. No cable is needed, and nothing is changed.
//!
//! `kenwood_tmd750::TmD750::bluetooth` says how to pair a radio. Everything
//! else that the other examples do with `radio` works in the same way.
//!
//! Run:
//! `cargo run -p kenwood-tmd750 --features bluetooth --example over_bluetooth`
//!
//! Pass the address of the radio when more than one is paired:
//! `cargo run -p kenwood-tmd750 --features bluetooth --example over_bluetooth -- 00:11:22:33:44:55`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = match std::env::args().nth(1) {
        Some(address) => TmD750::bluetooth_at(address.parse()?)?,
        None => TmD750::bluetooth().await?,
    };
    println!("{}", radio.read_status().await?);
    Ok(())
}
