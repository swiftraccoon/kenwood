//! Save the radio's settings, memory channels and lists in a file, or put such a
//! file back.
//!
//! Finds the radio on USB. It stops receiving meanwhile, and starts again
//! afterwards. Ctrl-C ends the program in order.
//!
//! Save the radio in a new file:
//! `cargo run -p kenwood-tmd750 --example backup -- radio.d750`
//!
//! Put `radio.d750` back, after saving what the radio holds now in a new file:
//! `cargo run -p kenwood-tmd750 --example backup -- before.d750 --restore radio.d750`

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

use kenwood_tmd750::UsbRadio;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut radio = UsbRadio::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    radio.on_progress(|step| eprint!("\r{step}\x1B[K"));
    match arguments.as_slice() {
        [file] => {
            let _saved = radio.back_up(file).await?;
            println!("\nThe radio is saved in {file}.");
        }
        [backup, option, file] if option == "--restore" => {
            let report = radio.restore(backup, file).await?;
            println!("\n{report}");
        }
        _ => return Err("name a new file, or NEW_FILE --restore FILE".into()),
    }
    Ok(())
}
