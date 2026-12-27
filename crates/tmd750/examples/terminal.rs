//! Make the radio a D-STAR modem until Ctrl-C, and show what the modem says it is.
//!
//! Both USB ports of the radio have to be connected: one becomes the modem, and the
//! other one goes on taking commands. The radio starts again when the mode is turned
//! on, and when it is turned off.
//!
//! Name two new files, for what the radio holds before each of the two:
//! `cargo run -p kenwood-tmd750 --example terminal -- before.d750 between.d750`

mod unused; // Leave this out of a program of your own.

use std::time::Duration;

use kenwood_tmd750::TmD750;
use mmdvm::probe::probe_version;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files = std::env::args().skip(1);
    let (Some(before), Some(between)) = (files.next(), files.next()) else {
        return Err("name two new files".into());
    };
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let (mut modem, report) = radio.start_terminal(before).await?;

    // Your program makes its D-STAR calls here. `radio` takes commands meanwhile.
    match probe_version(&mut modem, Duration::from_secs(2)).await {
        Ok(version) => println!("The modem is {}.", version.description()),
        Err(error) => eprintln!("{error}"),
    }
    println!("Press Ctrl-C to turn it off.");
    radio.stop_handle().stopped().await;

    drop(modem);
    println!("{}", radio.change_settings(between, report.undo()).await?);
    Ok(())
}
