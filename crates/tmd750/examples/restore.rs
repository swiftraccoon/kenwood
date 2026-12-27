//! Put the settings, memory channels and lists of a saved file back into the
//! radio, after saving what it holds now in a new file.
//!
//! The file can come from the example `backup`, from the radio (Menu 800) or
//! from the program MCP-D750. The radio stops receiving meanwhile, and starts
//! again afterwards. Ctrl-C ends the program in order.
//!
//! Put `radio.d750` back:
//! `cargo run -p kenwood-tmd750 --example restore -- before.d750 radio.d750`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files = std::env::args().skip(1);
    let (Some(new), Some(saved)) = (files.next(), files.next()) else {
        return Err("name a new file, and the file to put back".into());
    };
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    radio.on_progress(|step| eprint!("\r{step}\x1B[K"));
    println!("\n{}", radio.restore(new, saved).await?);
    Ok(())
}
