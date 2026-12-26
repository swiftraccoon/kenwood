//! What a station reports of the packets that come, and its list of stations.

use std::num::NonZeroUsize;
use std::time::Duration;

use aprs::{
    AprsData, AprsSymbol, Fahrenheit, Speed, ThreeDigitWeatherValue, WindDirection, standard_path,
};
use aprs_station::{StationConfig, StationError, StationEvent};
use ax25_codec::Ax25Packet;
use kiss_link::{NoPacket, Received};
use kiss_tnc::KissError;
use nmea_codec::Position;
use tokio::time::Instant;

use crate::{TestResult, config, fill_in, next, packet_event, parse, station, stays_quiet};

#[test]
fn the_defaults_of_a_station() -> TestResult {
    let config = config()?;
    let header = config.header.ok_or("no header")?;
    assert_eq!(header.source().to_string(), "N0CALL-7", "address");
    assert_eq!(header.tocall().as_str(), "APZ001", "tocall");
    assert_eq!(header.path(), &standard_path(), "path");
    assert_eq!(config.symbol, AprsSymbol::CAR, "symbol");
    assert_eq!(config.comment.as_str(), "", "comment");
    assert_eq!(config.query_position, None, "no answer to a query");
    assert!(config.acknowledge, "messages are acknowledged");
    assert!(config.digipeater.is_none(), "no digipeater");
    assert_eq!(config.max_stations.get(), 500, "stations");
    assert_eq!(config.station_timeout, Duration::from_hours(1), "timeout");
    assert!(StationConfig::default().header.is_none(), "receive-only");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_packet_is_one_event_with_all_that_it_says() -> TestResult {
    let (mut station, radio) = station(config()?);
    let packet = "W1AW-11>APZ001,WIDE1-1*:!3515.00N/09745.00W>On the road";
    radio.hears(packet)?;

    let AprsData::Position(report) = packet_event(&mut station, packet).await? else {
        return Err("no position".into());
    };
    let position = Position::new(35.25, -97.75)?;
    assert_eq!(report.position(), position, "in the event");
    let entry = station
        .stations()
        .get(&"W1AW-11".parse()?)
        .ok_or("the station is not in the list")?;
    assert_eq!(entry.position(), Some(position), "in the list");
    assert_eq!(entry.last_path().to_string(), "WIDE1-1*", "its path");

    stays_quiet(&mut station, Duration::from_mins(30)).await?;
    assert!(radio.sent().is_empty(), "nothing is sent");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_weather_report_has_its_values_with_and_without_a_position() -> TestResult {
    let (mut station, radio) = station(config()?);

    let packet = "N0TEST-13>APZ001:!3515.00N/09745.00W_090/010g015t072";
    radio.hears(packet)?;
    let AprsData::Position(report) = packet_event(&mut station, packet).await? else {
        return Err("no position".into());
    };
    let weather = report.weather().ok_or("no weather")?;
    assert_eq!(
        weather.wind_direction().map(WindDirection::degrees),
        Some(90),
        "wind direction"
    );
    assert_eq!(
        weather.wind_speed().map(ThreeDigitWeatherValue::value),
        Some(10),
        "wind speed"
    );
    assert_eq!(
        weather.wind_gust().map(ThreeDigitWeatherValue::value),
        Some(15),
        "gust"
    );
    assert_eq!(
        weather.temperature().map(Fahrenheit::get),
        Some(72),
        "temperature"
    );

    let packet = "N0TEST-13>APZ001:_01011234c...s...g...t072";
    radio.hears(packet)?;
    let AprsData::PositionlessWeather(report) = packet_event(&mut station, packet).await? else {
        return Err("no weather".into());
    };
    assert_eq!(
        report.weather().temperature().map(Fahrenheit::get),
        Some(72),
        "temperature without a position"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_packet_that_cannot_be_read_is_an_event_too() -> TestResult {
    let (mut station, radio) = station(config()?);
    let unknown = parse("W1AW>APZ001:XUNKNOWN_DATA_TYPE")?;
    // A frame of a connection between two stations, not of APRS.
    let connected = Ax25Packet::from_bytes(&{
        let mut bytes = parse("W1AW>N0TEST:")?.to_bytes();
        bytes.truncate(14);
        bytes.push(0x3F);
        bytes
    })?;
    for packet in [unknown, connected] {
        radio.brings(Received::Packet(packet.clone()));
        let event = next(&mut station).await?;
        assert!(
            matches!(&event, StationEvent::PacketReceived { packet: got, data: Err(_) } if *got == packet),
            "{event:?}"
        );
    }
    assert!(station.stations().is_empty(), "neither is in the list");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_damaged_frame_is_an_event_and_the_station_goes_on() -> TestResult {
    let (mut station, radio) = station(config()?);
    let damaged = NoPacket::Damaged(KissError::InvalidEscapeSequence);
    let packet = "W1AW>APZ001:>On the air";
    radio.brings(Received::NoPacket(damaged.clone()));
    radio.hears(packet)?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::NoPacket(damaged),
        "the damaged frame"
    );
    let _status = packet_event(&mut station, packet).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_receive_only_station_receives_and_sends_nothing() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        query_position: Some(Position::new(35.25, -97.75)?),
        digipeater: Some(fill_in()?),
        ..StationConfig::default()
    });
    for packet in [
        "W1AW>APZ001,WIDE1-1:!3515.00N/09745.00W>On the road",
        "W1AW>APZ001,WIDE1-1::N0CALL   :?APRSP{1",
    ] {
        radio.hears(packet)?;
        let _data = packet_event(&mut station, packet).await?;
    }
    stays_quiet(&mut station, Duration::from_mins(5)).await?;
    assert_eq!(station.stations().len(), 1, "the station is in the list");

    let position = Position::new(35.25, -97.75)?;
    let speed = Speed::from_kmh(50.0)?;
    let results = [
        (
            "queue_message",
            station
                .queue_message(&"W1AW".parse()?, &"Hello".parse()?)
                .map(drop),
        ),
        ("queue_position", station.queue_position(position)),
        (
            "queue_packet",
            station.queue_packet(parse("N0CALL>APZ001:>Hello")?),
        ),
        (
            "update_motion",
            station.update_motion(speed, None, position).map(drop),
        ),
    ];
    for (name, result) in results {
        assert_eq!(result, Err(StationError::ReceiveOnly), "{name}");
    }
    station.flush().await?;
    assert!(radio.sent().is_empty(), "nothing is sent");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_leaves_the_list_when_it_was_not_heard_for_its_time() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        station_timeout: Duration::from_mins(10),
        ..config()?
    });
    radio.hears("W1AW>APZ001:>first")?;
    let _event = next(&mut station).await?;
    stays_quiet(&mut station, Duration::from_mins(6)).await?;
    radio.hears("N0TEST>APZ001:>second")?;
    let _event = next(&mut station).await?;

    stays_quiet(&mut station, Duration::from_millis(239_999)).await?;
    assert_eq!(station.stations().len(), 2, "just before ten minutes");
    stays_quiet(&mut station, Duration::from_millis(2)).await?;
    assert_eq!(station.stations().len(), 1, "after ten minutes");
    stays_quiet(&mut station, Duration::from_mins(6)).await?;
    assert!(station.stations().is_empty(), "after ten more minutes");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_list_has_room_for_as_many_stations_as_configured() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        max_stations: NonZeroUsize::new(2).ok_or("two is not zero")?,
        ..config()?
    });
    for source in ["W1AW-1", "W1AW-2", "W1AW-3"] {
        radio.hears(&format!("{source}>APZ001:>Hello"))?;
        let _event = next(&mut station).await?;
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    let heard: Vec<_> = station
        .stations()
        .recent()
        .iter()
        .map(|entry| entry.address().to_string())
        .collect();
    assert_eq!(heard, ["W1AW-3", "W1AW-2"], "the oldest one is gone");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_with_nothing_to_do_does_not_wake_up() -> TestResult {
    let (mut station, radio) = station(config()?);
    let start = Instant::now();
    stays_quiet(&mut station, Duration::from_hours(10)).await?;
    assert_eq!(start.elapsed(), Duration::from_hours(10), "the time passes");
    assert_eq!(radio.receives(), 1, "it waits once");
    Ok(())
}

#[test]
fn the_debug_text_counts_stations_and_messages() -> TestResult {
    let (mut station, _radio) = station(config()?);
    let _id = station.queue_message(&"W1AW".parse()?, &"Hello".parse()?)?;
    let text = format!("{station:?}");
    assert!(text.contains("stations: 0, waiting_messages: 1"), "{text}");
    Ok(())
}

#[test]
fn the_calls_of_a_station_can_move_between_threads() -> TestResult {
    fn is_send<T: Send>(_: T) {}

    let (mut station, _radio) = station(config()?);
    is_send(station.next_event());
    is_send(station.flush());
    is_send(station);
    Ok(())
}
