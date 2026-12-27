//! Show what the radio is set to. Nothing is changed.
//!
//! The radio stops receiving while its settings are read, and starts again afterwards.
//! Ctrl-C ends the program in order.
//!
//! Every setting, or those whose name holds each of some words:
//! `cargo run -p kenwood-tmd750 --example settings`
//! `cargo run -p kenwood-tmd750 --example settings -- beep volume`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::{Setting, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let mut wanted: Vec<Setting> = Setting::matching(&words.join(" ")).collect();
    if words.is_empty() {
        wanted.extend(Setting::ALL);
    }

    let mut radio = TmD750::find()?;
    // A program that is killed here would leave the radio in programming mode.
    radio.stop_when(tokio::signal::ctrl_c());
    let settings = radio.read_settings().await?;
    println!("Profile in use: {}", settings.active_profile());
    for setting in wanted {
        println!("{setting}: {}", settings.get(setting));
    }
    Ok(())
}
