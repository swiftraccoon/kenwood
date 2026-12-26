//! Show what the radio is set to, or change settings.
//!
//! Finds the radio on USB. The radio stops receiving while its settings are read
//! or written, and starts again afterwards. A change saves the radio's settings,
//! memory channels and lists in a new file first. Ctrl-C ends the program in order.
//!
//! Every setting, or those whose name holds each of some words:
//! `cargo run -p kenwood-tmd750 --example settings`
//! `cargo run -p kenwood-tmd750 --example settings -- beep volume`
//!
//! Change one or more settings:
//! `cargo run -p kenwood-tmd750 --example settings -- --change before.d750 "Beep Volume=Level 3"`

// Dev-dependencies visible to every kenwood-tmd750 example target but unused
// here, acknowledged so `unused_crate_dependencies` stays silent.
use ax25_codec as _;
use checked_newtype as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::{Change, Setting, UsbRadio};

/// The change that `NAME=VALUE` asks for.
fn change(text: &str) -> Result<Change, Box<dyn std::error::Error>> {
    let (name, value) = text
        .split_once('=')
        .ok_or("write each change as NAME=VALUE")?;
    Ok(name.parse::<Setting>()?.to(value)?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut radio = UsbRadio::find()?;
    // A program that is killed here would leave the radio in programming mode.
    radio.stop_when(tokio::signal::ctrl_c());

    if let [option, backup, changes @ ..] = arguments.as_slice()
        && option == "--change"
    {
        let changes: Vec<Change> = changes
            .iter()
            .map(|text| change(text))
            .collect::<Result<_, _>>()?;
        println!("{}", radio.change_settings(backup, changes).await?);
        return Ok(());
    }

    let wanted: Vec<Setting> = if arguments.is_empty() {
        Setting::ALL.to_vec()
    } else {
        Setting::matching(&arguments.join(" ")).collect()
    };
    let settings = radio.read_settings().await?;
    println!("Profile in use: {}", settings.active_profile());
    for setting in wanted {
        println!("{setting}: {}", settings.get(setting));
    }
    Ok(())
}
