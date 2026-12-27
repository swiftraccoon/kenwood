//! Erase the APRS stations, the APRS messages and the D-STAR calls that the radio has
//! received. The example `received` prints them.
//!
//! Everything that the radio holds is saved in a new file before. The radio stops
//! receiving meanwhile, and starts again afterwards.
//!
//! Run: `cargo run -p kenwood-tmd750 --example erase_received -- before.d750`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::{MemoryPart, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backup = std::env::args().nth(1).ok_or("name a new file")?;
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let report = radio
        .change_memory_with(backup, &[MemoryPart::ReceivedLists], |memory| {
            AprsStations::default().store(memory)?;
            AprsMessages::default().store(memory)?;
            RxHistory::default().store(memory)?;
            Ok(())
        })
        .await?;
    println!("{report}");
    Ok(())
}
