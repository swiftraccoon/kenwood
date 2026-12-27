//! Store what band A is tuned to as a memory channel with a name.
//!
//! Everything that the radio holds is saved in a new file before. The radio
//! stops receiving meanwhile, and starts again afterwards.
//!
//! Store channel 040:
//! `cargo run -p kenwood-tmd750 --example channel -- before.d750 40 "Club repeater"`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::types::{CatMemoryChannelRecord, ChannelName, MemoryChannelAddress};
use kenwood_tmd750::{Band, Channels, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [backup, number, name] = arguments.as_slice() else {
        return Err("give a new file, a number from 0 to 999, and a name".into());
    };
    let channel = MemoryChannelAddress::regular(number.parse()?)?;
    let name: ChannelName = name.parse()?;

    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    let tuned = radio.read_status().await?.band(Band::A).details().clone();
    let record = CatMemoryChannelRecord::from_channel(tuned, false);
    let report = radio
        .change_memory(backup, move |memory| {
            let mut channels = Channels::read(memory)?;
            channels.set(channel, &record)?;
            channels.set_name(channel, name);
            channels.store(memory)?;
            Ok(())
        })
        .await?;
    println!("{report}");
    Ok(())
}
