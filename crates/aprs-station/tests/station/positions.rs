//! Positions and other packets that the program sends.

use std::time::Duration;

use aprs::{
    AprsFrameHeader, AprsSymbol, Course, Heading, MiceReport, MiceSpeed, MiceStatusText,
    SmartBeaconingConfig, Speed, standard_path,
};
use aprs_station::{AprsStation, StationConfig, StationEvent};
use nmea_codec::Position;
use tokio::time::advance;

use crate::radio::Port;
use crate::{TestResult, config, next, packet_event, parse, station, stays_quiet};

/// The packet with the position 35.25, -97.75.
const HOME: &str = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1:!3515.00N/09745.00W>";

fn home() -> TestResult<Position> {
    Ok(Position::new(35.25, -97.75)?)
}

#[test]
fn the_default_smart_beaconing_is_that_of_a_new_radio() {
    let smart = SmartBeaconingConfig::default();
    let values = [
        ("low speed", smart.low_speed().as_kmh(), 8.046_72),
        ("high speed", smart.high_speed().as_kmh(), 112.654_08),
        ("turn slope", smart.turn_slope(), 41.842_944),
        ("turn", smart.turn_minimum().as_degrees(), 28.0),
    ];
    for (name, value, expected) in values {
        assert!((value - expected).abs() < 1e-9, "{name}: {value}");
    }
    assert_eq!(smart.slow_rate_secs(), 1800, "slow rate");
    assert_eq!(smart.fast_rate_secs(), 120, "fast rate");
    assert_eq!(smart.turn_time_secs(), 60, "turn time");
}

#[tokio::test(start_paused = true)]
async fn a_position_has_the_symbol_and_the_comment_of_the_station() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        symbol: AprsSymbol::HOUSE,
        comment: "Home".parse()?,
        ..config()?
    });
    station.queue_position(home()?)?;
    assert!(radio.sent().is_empty(), "queueing sends nothing");
    station.flush().await?;
    assert_eq!(
        radio.sent(),
        ["N0CALL-7>APZ001,WIDE1-1,WIDE2-1:!3515.00N/09745.00W-Home"],
        "one packet"
    );
    stays_quiet(&mut station, Duration::from_hours(1)).await?;
    assert!(radio.sent().is_empty(), "it is sent once");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn any_packet_goes_out_once_as_it_is_and_in_its_order() -> TestResult {
    let (mut station, radio) = station(config()?);
    let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, "WIDE2-2".parse()?);
    let packets = [
        header.clone().status(&"On the air".parse()?),
        header
            .clone()
            .message(&"W1AW-3".parse()?, &"Hello".parse()?, None),
        header.position_compressed(home()?, AprsSymbol::CAR, &"On the road".parse()?),
    ];
    let expected = packets.each_ref().map(ToString::to_string);
    for packet in packets {
        station.queue_packet(packet)?;
    }
    stays_quiet(&mut station, Duration::from_mins(5)).await?;
    assert_eq!(radio.sent(), expected, "each packet once");
    assert_eq!(
        station.waiting_messages(),
        0,
        "no acknowledgement is missing"
    );
    Ok(())
}

/// Moves the station east at 50 km/h. Returns whether that sends a position.
fn moves(station: &mut AprsStation<Port>, position: Position) -> TestResult<bool> {
    let speed = Speed::from_kmh(50.0)?;
    Ok(station.update_motion(speed, Some(Heading::new(90.0)?), position)?)
}

#[tokio::test(start_paused = true)]
async fn a_moving_station_sends_its_position_when_it_is_time() -> TestResult {
    let (mut station, radio) = station(config()?);
    assert!(moves(&mut station, home()?)?, "the first position");
    assert!(!moves(&mut station, home()?)?, "the next one waits");
    station.flush().await?;
    assert_eq!(radio.sent(), [HOME], "one position");

    // 120 s at 70 mph are 270 s at 50 km/h.
    advance(Duration::from_secs(269)).await;
    assert!(!moves(&mut station, home()?)?, "just before");
    advance(Duration::from_secs(1)).await;
    assert!(moves(&mut station, home()?)?, "after 270 s");
    station.flush().await?;
    assert_eq!(radio.sent(), [HOME], "one more");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_position_of_the_program_delays_the_next_one_of_a_moving_station() -> TestResult {
    let mice = MiceReport::new(
        home()?,
        MiceSpeed::new(25)?,
        Course::new(90)?,
        AprsSymbol::CAR,
        MiceStatusText::default(),
    )?;
    let own = mice.clone().to_packet("N0CALL-7".parse()?, standard_path());
    let other = mice.to_packet("N0TEST".parse()?, standard_path());
    let status = parse("N0CALL-7>APZ001:>On the air")?;
    for (name, packet, delays) in [
        ("own position", own, true),
        ("position of another station", other, false),
        ("status", status, false),
    ] {
        let (mut station, _radio) = station(config()?);
        assert!(moves(&mut station, home()?)?, "{name}: the first position");
        advance(Duration::from_secs(200)).await;
        station.queue_packet(packet)?;
        advance(Duration::from_secs(100)).await;
        assert_eq!(moves(&mut station, home()?)?, !delays, "{name}");
    }

    let (mut station, _radio) = station(config()?);
    station.queue_position(home()?)?;
    assert!(!moves(&mut station, home()?)?, "queue_position counts too");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_moving_station_answers_with_its_last_position() -> TestResult {
    let question = "W1AW-3>APZ001::N0CALL-7 :?APRSP";
    let there = Position::new(35.0, -97.5)?;
    for (query_position, answer) in [
        (
            Some(home()?),
            Some("N0CALL-7>APZ001,WIDE1-1,WIDE2-1:!3500.00N/09730.00W>"),
        ),
        (None, None),
    ] {
        let (mut station, radio) = station(StationConfig {
            query_position,
            ..config()?
        });
        let _is_sent = moves(&mut station, there)?;
        station.flush().await?;
        let _position = radio.sent();
        radio.hears(question)?;
        let _data = packet_event(&mut station, question).await?;
        assert_eq!(radio.sent(), Vec::from_iter(answer), "{query_position:?}");
        let event = next(&mut station).await?;
        assert_eq!(
            matches!(event, StationEvent::QueryAnswered { .. }),
            answer.is_some(),
            "{event:?}"
        );
    }
    Ok(())
}
