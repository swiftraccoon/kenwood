//! Make the radio a D-STAR modem until Ctrl-C, and show what the modem says it
//! is.
//!
//! Both USB ports of the radio have to be connected: one becomes the modem, and
//! the other one goes on taking commands. The radio starts again when the mode
//! is turned on, and when it is turned off.
//!
//! Name a new file, for what the radio holds before:
//! `cargo run -p kenwood-tmd750 --example terminal -- before.d750`

mod unused; // Leave this out of a program of your own.

use std::time::Duration;

use kenwood_tmd750::TmD750;
use mmdvm::probe::probe_version;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backup = std::env::args().nth(1).ok_or("name a new file")?;
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let run = radio.run_terminal(backup, async |mut terminal| {
        // Your program makes its D-STAR calls here.
        let version = probe_version(&mut terminal.modem, Duration::from_secs(2)).await?;
        println!("The modem is {}.", version.description());
        println!("{}", terminal.radio.read_status().await?);

        println!("Press Ctrl-C to turn it off.");
        terminal.radio.stop_handle().stopped().await;
        Ok(())
    });
    run.await?;
    println!("The radio is set as before.");
    Ok(())
}
