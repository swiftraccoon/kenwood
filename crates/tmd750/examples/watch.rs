//! Print every change of frequency, mode, channel, signal and the rest of the
//! radio's status as it happens, until Ctrl-C.
//!
//! The radio stays in operation, and nothing is changed. When it is turned off,
//! the program waits until it is back.
//!
//! Run: `cargo run -p kenwood-tmd750 --example watch`

mod unused; // Leave this out of a program of your own.

use std::time::Duration;

use kenwood_tmd750::TmD750;

/// Print the status and then every change, until the connection is lost.
async fn watch() -> Result<(), Box<dyn std::error::Error>> {
    let mut live = TmD750::find()?.watch().await?;
    println!("{}", live.status());
    while let Some(event) = live.next().await {
        match event {
            Ok(event) => println!("{event}"),
            Err(error) => eprintln!("{error}"),
        }
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ! {
    loop {
        if let Err(error) = watch().await {
            eprintln!("{error}");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
