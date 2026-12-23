//! The digipeater of a station.

use std::num::NonZeroUsize;
use std::time::Duration;

use aprs::{DigipeaterLimits, DigipeaterQueue};
use aprs_station::{StationConfig, StationEvent};
use tokio::time::{Instant, advance};

use crate::{TestResult, config, fill_in, next, packet_event, parse, station, stays_quiet};

#[tokio::test(start_paused = true)]
async fn a_packet_is_passed_on_at_once() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?),
        ..config()?
    });
    let packet = "W1AW-11>APZ001,WIDE1-1,WIDE2-1:>Mobile";
    let relayed = "W1AW-11>APZ001,N0CALL-7*,WIDE2-1:>Mobile";
    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    assert_eq!(radio.sent(), [relayed], "sent before the first event");
    assert_eq!(
        next(&mut station).await?,
        StationEvent::PacketRelayed(parse(relayed)?),
        "the packet that was sent"
    );
    assert_eq!(station.stations().len(), 1, "the station is in the list");

    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    stays_quiet(&mut station, Duration::from_secs(1)).await?;
    assert!(radio.sent().is_empty(), "a copy is not passed on");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_message_to_the_digipeater_itself_is_passed_on_reported_and_acknowledged() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?),
        ..config()?
    });
    let packet = "W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello{42";
    let relayed = "W1AW-3>APZ001,N0CALL-7*::N0CALL-7 :Hello{42";
    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    assert_eq!(
        radio.sent(),
        [relayed, "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42",],
        "the packet, and the acknowledgement"
    );
    let events = [next(&mut station).await?, next(&mut station).await?];
    assert!(
        matches!(&events, [
            StationEvent::MessageReceived { from, .. },
            StationEvent::PacketRelayed(packet),
        ] if from.to_string() == "W1AW-3" && packet.to_string() == relayed),
        "{events:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_packets_of_the_station_are_not_passed_on() -> TestResult {
    let own = "N0CALL-9>APZ001,W1AW*,WIDE1-1:>Heard through another digipeater";
    // The digipeater has another address than the station.
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?),
        ..StationConfig::new("N0CALL-9".parse()?, "APZ001".parse()?)
    });
    radio.hears(own)?;
    let _data = packet_event(&mut station, own).await?;
    stays_quiet(&mut station, Duration::from_secs(1)).await?;
    assert!(radio.sent().is_empty(), "nothing is sent");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_digipeater_can_wait_for_others() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?.with_viscous_delay(Duration::from_secs(5))),
        ..config()?
    });

    let start = Instant::now();
    let first = "W1AW-11>APZ001,WIDE1-1:>first";
    let second = "W1AW-11>APZ001,WIDE1-1:>second";
    radio.hears(first)?;
    let _data = packet_event(&mut station, first).await?;
    advance(Duration::from_secs(2)).await;
    radio.hears(second)?;
    let _data = packet_event(&mut station, second).await?;
    assert!(radio.sent().is_empty(), "both packets wait");

    // Another digipeater passes the second one on.
    let copy = "W1AW-11>APZ001,N0TEST*:>second";
    radio.hears(copy)?;
    let _data = packet_event(&mut station, copy).await?;
    let relayed = "W1AW-11>APZ001,N0CALL-7*:>first";
    assert_eq!(
        next(&mut station).await?,
        StationEvent::PacketRelayed(parse(relayed)?),
        "the first packet"
    );
    assert_eq!(start.elapsed(), Duration::from_secs(5), "its delay");
    assert_eq!(radio.sent(), [relayed], "the first packet");
    stays_quiet(&mut station, Duration::from_mins(5)).await?;
    assert!(radio.sent().is_empty(), "the second one stays");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_full_digipeater_says_so_and_the_packet_is_still_read() -> TestResult {
    let limits = DigipeaterLimits {
        dedup_entries: NonZeroUsize::MIN,
        ..DigipeaterLimits::default()
    };
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?.with_limits(limits)),
        ..config()?
    });
    let first = "W1AW-3>APZ001,WIDE1-1:>first";
    radio.hears(first)?;
    let _data = packet_event(&mut station, first).await?;
    let _relayed = next(&mut station).await?;

    let second = "W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello";
    radio.hears(second)?;
    let _data = packet_event(&mut station, second).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::DigipeaterFull(DigipeaterQueue::Dedup),
        "no room"
    );
    let event = next(&mut station).await?;
    assert!(
        matches!(event, StationEvent::MessageReceived { .. }),
        "{event:?}"
    );
    Ok(())
}
