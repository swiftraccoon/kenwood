//! Change one or more settings of the radio, each by its name or menu number.
//!
//! The radio stops receiving meanwhile, and starts again afterwards. Its
//! settings, memory channels and lists are saved in a new file before, except
//! when each setting has a command of its own. Ctrl-C ends the program in
//! order.
//!
//! The example `settings` shows the names and values. Change two settings:
//! `cargo run -p kenwood-tmd750 --example change_settings -- before.d750 "Beep Volume=Level 3" 920=On`

mod unused; // Leave this out of a program of your own.

use kenwood_tmd750::{Change, Setting, TmD750};

/// The change that `NAME=VALUE` asks for.
fn change(text: &str) -> Result<Change, Box<dyn std::error::Error>> {
    let (name, value) = text.split_once('=').ok_or("write each as NAME=VALUE")?;
    Ok(name.parse::<Setting>()?.to(value)?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let backup = arguments.next().ok_or("name a new file, and changes")?;
    let changes: Result<Vec<Change>, _> = arguments.map(|text| change(&text)).collect();
    let changes = changes?;

    let mut radio = TmD750::find()?;
    radio.stop_when(tokio::signal::ctrl_c());
    println!("{}", radio.change_settings(backup, changes).await?);
    Ok(())
}
