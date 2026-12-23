//! A station whose modem the test plays. The clock stands still and jumps to
//! the next time for which something waits.

use std::time::Duration;

use aprs::{AprsData, AprsMessage, Digipeater, DigipeaterAliases};
use aprs_station::{AprsStation, StationConfig, StationEvent};
use ax25_codec::Ax25Packet;
use tokio::time::timeout;

use crate::radio::{Port, Radio};

mod digipeater;
mod dropped;
mod failures;
mod igate;
#[path = "../../../kiss-link/tests/link/line.rs"]
mod line;
mod messages;
mod positions;
mod radio;
mod received;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The configuration of `N0CALL-7`.
fn config() -> TestResult<StationConfig> {
    Ok(StationConfig::new("N0CALL-7".parse()?, "APZ001".parse()?))
}

/// The digipeater `N0CALL-7` for `WIDE1-1`.
fn fill_in() -> TestResult<Digipeater> {
    let aliases = DigipeaterAliases {
        uidigipeat: vec!["WIDE1-1".parse()?],
        ..DigipeaterAliases::default()
    };
    Ok(Digipeater::new("N0CALL-7".parse()?, aliases))
}

/// A station with this configuration and its radio.
fn station(config: StationConfig) -> (AprsStation<Port>, Radio) {
    let radio = Radio::default();
    (AprsStation::new(radio.port(), config), radio)
}

/// The next event. One has to come within a day.
async fn next(station: &mut AprsStation<Port>) -> TestResult<StationEvent> {
    Ok(timeout(Duration::from_hours(24), station.next_event()).await??)
}

/// Checks that nothing happens for this long.
async fn stays_quiet(station: &mut AprsStation<Port>, time: Duration) -> TestResult {
    match timeout(time, station.next_event()).await {
        Err(_nothing) => Ok(()),
        Ok(event) => Err(format!("{:?}", event?).into()),
    }
}

/// Takes the event of a packet, and checks that it is this one.
async fn packet_event(station: &mut AprsStation<Port>, packet: &str) -> TestResult<AprsData> {
    match next(station).await? {
        StationEvent::PacketReceived { packet: got, data } if got == parse(packet)? => Ok(data?),
        other => Err(format!("{packet}: {other:?}").into()),
    }
}

fn parse(packet: &str) -> TestResult<Ax25Packet> {
    Ok(Ax25Packet::from_text(packet.as_bytes())?)
}

fn message(information: &str) -> TestResult<AprsMessage> {
    Ok(AprsMessage::from_bytes(information.as_bytes())?)
}
