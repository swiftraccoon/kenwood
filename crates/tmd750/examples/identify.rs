//! Print which radio this is: its model, firmware and type, its serial number and its
//! clock. Nothing is changed.
//!
//! Run: `cargo run -p kenwood-tmd750 --example identify`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?.connect().await?;
    println!("{}", radio.identify().await?);
    println!("Serial number: {}", radio.get_serial_information().await?);
    println!("Clock: {}", radio.get_real_time_clock().await?);
    radio.close().await?;
    Ok(())
}
