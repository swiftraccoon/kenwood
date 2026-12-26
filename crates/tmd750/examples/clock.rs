//! Set the clock of the radio from that of the computer.
//!
//! Finds the radio on USB. The argument is how far the local time is ahead of UTC,
//! in hours and minutes, such as `-0400` or `+0530`. Without it the clock gets UTC.
//!
//! Run: `cargo run -p kenwood-tmd750 --example clock -- $(date +%z)`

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

use std::time::SystemTime;

use kenwood_tmd750::UsbRadio;
use kenwood_tmd750::types::RealTimeClock;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ahead: i64 = std::env::args()
        .nth(1)
        .map_or(Ok(0), |offset| offset.parse())?;
    let ahead = (ahead / 100 * 60 + ahead % 100) * 60;

    let mut radio = UsbRadio::find()?.connect().await?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let clock = RealTimeClock::from_unix_time(i64::try_from(now.as_secs())? + ahead)?;
    radio.set_real_time_clock(clock).await?;
    println!("{clock}");
    Ok(())
}
