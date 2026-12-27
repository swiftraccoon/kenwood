//! Talk to a D-STAR reflector with the radio until Ctrl-C.
//!
//! Both USB ports of the radio have to be connected: one becomes the modem, and
//! the other one goes on taking commands. The radio starts again when this
//! begins and when it ends.
//!
//! To talk, press PTT and speak. The Reflector menu of the radio says what PTT
//! does (press and hold the key TO, and select Reflector): "Use Reflector" is
//! to talk, "Link to Reflector" asks for another reflector, and "Unlink
//! Reflector" for the end of the link. A program can change it before, with
//! `memory::gateway_destination`.
//!
//! Name your callsign, a REF reflector with its module, and a new file for what
//! the radio holds before:
//! `cargo run -p kenwood-tmd750 --example reflector -- N0CALL REF030C
//! before.d750`

mod unused; // Leave this out of a program of your own.

use dstar_station::{DstarStation, StationConfig, StationEvent};
use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [callsign, reflector, backup] = words.as_slice() else {
        return Err("name your callsign, a reflector and a new file".into());
    };
    let mut radio = TmD750::find()?;
    let station = DstarStation::new(StationConfig::new(callsign.parse()?));
    station.link(&reflector.parse()?).await?;

    radio.stop_when(tokio::signal::ctrl_c());
    let run = radio.run_terminal(backup, async |terminal| {
        station.attach(terminal.modem).await?;
        println!("The radio is linked to {reflector}. Press Ctrl-C to end this.");
        if terminal.lacks_callsign {
            println!("It transmits nothing yet: enter your callsign in Menu 651.");
        }
        loop {
            let event = station.next_event().await?;
            println!("{event}");
            if let StationEvent::Dialed(command) = event {
                match station.follow(&command).await {
                    Ok(state) => println!("{state}"),
                    Err(error) => println!("{error}"),
                }
            }
        }
    });
    let ended = run.await;
    station.stop().await;
    Ok(ended?)
}
