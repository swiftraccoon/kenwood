//! Print the APRS stations, the APRS messages and the D-STAR calls that the
//! radio has received. Nothing is changed.
//!
//! The radio stops receiving while its memory is read, and starts again
//! afterwards. The example `erase_received` erases these lists.
//!
//! Run: `cargo run -p kenwood-tmd750 --example received`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::{MemoryPart, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let lists = MemoryPart::ReceivedLists.regions();
    let memory = radio.read_memory(&lists).await?;

    let stations = AprsStations::read(&memory)?;
    println!("{} APRS stations", stations.len());
    for station in stations.iter() {
        println!("  {}: {}", station.name(), station.text());
    }
    let messages = AprsMessages::read(&memory)?;
    println!("{} APRS messages", messages.len());
    for message in messages.iter() {
        println!("  {}: {}", message.callsign(), message.text());
    }
    let calls = RxHistory::read(&memory)?;
    println!("{} D-STAR calls", calls.len());
    for call in calls.iter() {
        println!("  {}: {}", call.my_callsign(), call.message());
    }
    Ok(())
}
