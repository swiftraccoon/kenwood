//! A connection that fails, and a station that goes on with another one.

use std::time::Duration;

use aprs_station::{StationConfig, StationEvent};
use tokio::time::advance;

use crate::radio::{BrokenCable, Radio};
use crate::{
    TestResult, config, fill_in, message, next, packet_event, parse, station, stays_quiet,
};

const ACK: &str = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42";

#[tokio::test(start_paused = true)]
async fn a_failed_connection_is_an_error_after_the_last_event() -> TestResult {
    let (mut station, radio) = station(config()?);
    // The packet comes in, and its acknowledgement does not go out.
    let packet = "W1AW-3>APZ001::N0CALL-7 :Hello{42";
    radio.hears(packet)?;
    radio.breaks_after_receiving();
    let _data = packet_event(&mut station, packet).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageReceived {
            from: "W1AW-3".parse()?,
            message: message(":N0CALL-7 :Hello{42")?,
        },
        "nothing is lost"
    );
    for call in 1..=2 {
        let result = station.next_event().await;
        assert_eq!(result, Err(BrokenCable), "call {call}");
        let result = station.flush().await;
        assert_eq!(result, Err(BrokenCable), "flush {call}");
    }
    assert!(radio.sent().is_empty(), "nothing goes out");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_goes_on_with_its_messages_and_its_memory() -> TestResult {
    let (mut station, radio) = station(config()?);
    let packet = "W1AW-3>APZ001::N0CALL-7 :Hello{42";
    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    let _message = next(&mut station).await?;
    assert_eq!(radio.sent(), [ACK], "the first connection works");

    radio.breaks();
    let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    station.queue_packet(parse("N0CALL-7>APZ001:>On the air")?)?;
    assert_eq!(station.next_event().await, Err(BrokenCable), "it fails");

    let (_port, paused) = station.pause();
    advance(Duration::from_mins(2)).await;
    let radio = Radio::default();
    let mut station = paused.resume(radio.port());
    assert_eq!(station.stations().len(), 1, "the list of stations");
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageSent { id, times: 1 },
        "the failed attempt does not count"
    );
    assert_eq!(
        radio.sent(),
        ["N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :Hello{1"],
        "the message goes out, the other packet does not"
    );
    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    stays_quiet(&mut station, Duration::from_secs(1)).await?;
    assert_eq!(radio.sent(), [ACK], "the copy is known");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn what_waited_for_the_digipeater_before_a_pause_is_too_old() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        digipeater: Some(fill_in()?.with_viscous_delay(Duration::from_secs(5))),
        ..config()?
    });
    let packet = "W1AW-11>APZ001,WIDE1-1:>Mobile";
    radio.hears(packet)?;
    let _data = packet_event(&mut station, packet).await?;
    let (port, paused) = station.pause();
    advance(Duration::from_mins(2)).await;

    let mut station = paused.resume(port);
    stays_quiet(&mut station, Duration::from_mins(5)).await?;
    assert!(radio.sent().is_empty(), "it is not passed on");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_port_comes_back() -> TestResult {
    let (mut station, radio) = station(config()?);
    station.queue_packet(parse("N0CALL-7>APZ001:>one")?)?;
    station.flush().await?;
    station.queue_packet(parse("N0CALL-7>APZ001:>two")?)?;
    let port = station.into_port();
    assert_eq!(
        radio.sent(),
        ["N0CALL-7>APZ001:>one"],
        "only what was flushed"
    );
    drop(port);
    Ok(())
}
