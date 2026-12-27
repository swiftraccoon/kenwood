//! Save the radio's settings, memory channels and lists in a new file. Nothing is
//! changed.
//!
//! The radio stops receiving meanwhile, and starts again afterwards. Ctrl-C ends the
//! program in order.
//!
//! Run: `cargo run -p kenwood-tmd750 --example backup -- radio.d750`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::args().nth(1).ok_or("name a new file")?;
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    radio.on_progress(|step| eprint!("\r{step}\x1B[K"));
    let _saved = radio.back_up(&file).await?;
    println!("\nThe radio is saved in {file}.");
    Ok(())
}
