//! Set the clock of the radio from that of the computer.
//!
//! The argument is how far the local time is ahead of UTC, in hours and
//! minutes, such as `-0400` or `+0530`. Without it the clock gets UTC. The
//! radio counts the seconds of the current minute by itself, so they are right
//! from the next full minute on.
//!
//! Run: `cargo run -p kenwood-tmd750 --example clock -- $(date +%z)`

mod unused; // Leave this out of a program of your own.

use std::time::SystemTime;

use kenwood_tmd750::TmD750;
use kenwood_tmd750::types::RealTimeClock;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ahead: i64 = std::env::args()
        .nth(1)
        .map_or(Ok(0), |offset| offset.parse())?;
    let ahead = (ahead / 100 * 60 + ahead % 100) * 60;

    let mut radio = TmD750::find()?.connect().await?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let clock = RealTimeClock::from_unix_time(i64::try_from(now.as_secs())? + ahead)?;
    radio.set_real_time_clock(clock).await?;
    radio.close().await?;
    println!("{clock}");
    Ok(())
}
