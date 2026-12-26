//! Prints what APRS-IS has about a station: its packets, those that it has
//! repeated as a digipeater, and the messages to it. It only receives.
//!
//! ```text
//! cargo run -p aprs-is --example monitor -- W1AW
//! cargo run -p aprs-is --example monitor -- W1AW r/35.25/-97.75/50
//! ```
//!
//! The first argument is the callsign without SSID, and the others are more
//! clauses of the filter. The times are UTC.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aprs_is::{AprsIsClient, AprsIsConfig, AprsIsEvent};

// Dependencies of the crate that this program does not use.
use ax25_codec as _;
use checked_newtype as _;
use nmea_codec as _;
use thiserror as _;
use tracing as _;

/// Return the time of the day in UTC, `HH:MM:SS`.
fn utc_label() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    format!("{h:02}:{m:02}:{s:02}")
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let Some(call) = args.next() else {
        println!("usage: monitor <CALLSIGN> [extra filter terms...]");
        std::process::exit(2);
    };
    let call = call.to_ascii_uppercase();

    let mut filter = format!("b/{call}* d/{call}* g/{call}*");
    for term in args {
        filter.push(' ');
        filter.push_str(&term);
    }

    // Another program with this callsign can stay logged in, as each one needs
    // an SSID of its own.
    let config = AprsIsConfig::receive_only(&format!("{call}-14"))?.with_raw_filter(&filter)?;

    println!(
        "[{}] connecting as {call}-14, filter: {filter}",
        utc_label()
    );
    let mut client = match AprsIsClient::connect(config).await {
        Ok(c) => c,
        Err(e) => {
            println!("[{}] connect failed: {e}", utc_label());
            std::process::exit(1);
        }
    };

    loop {
        if let Err(e) = client.maybe_send_keepalive().await {
            println!("[{}] keepalive failed: {e}", utc_label());
            break;
        }
        match tokio::time::timeout(Duration::from_secs(20), client.next_event()).await {
            Err(_nothing_came) => {}
            Ok(Ok(AprsIsEvent::Packet(pkt))) => {
                println!("[{}] {}", utc_label(), pkt.line());
            }
            Ok(Ok(AprsIsEvent::Comment(line))) => {
                println!("[{}] {line}", utc_label());
            }
            Ok(Ok(AprsIsEvent::LoggedIn { server })) => match server {
                Some(s) => println!("[{}] logged in to {s}", utc_label()),
                None => println!("[{}] logged in", utc_label()),
            },
            Ok(Ok(AprsIsEvent::LoginRejected { reason })) => {
                println!("[{}] login rejected: {reason}", utc_label());
                break;
            }
            Ok(Ok(AprsIsEvent::Disconnected)) => {
                println!("[{}] server disconnected", utc_label());
                break;
            }
            Ok(Err(e)) => {
                println!("[{}] error: {e}", utc_label());
                break;
            }
        }
    }
    Ok(())
}
