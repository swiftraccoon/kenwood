#![no_main]
//! Checks that every field of a stored APRS station and of a stored APRS
//! message can be read from any bytes, within its limits, and that a record
//! keeps them.

use kenwood_tmd750::memory::aprs_messages::AprsMessage;
use kenwood_tmd750::memory::aprs_stations::AprsStation;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some((record, _)) = data.split_first_chunk() {
        check_station(record);
    }
    if let Some((record, _)) = data.split_first_chunk() {
        check_message(record);
    }
});

fn check_station(record: &[u8; 256]) {
    let station = AprsStation::from_bytes(*record);
    assert_eq!(station.to_bytes(), *record, "a station keeps every byte");
    if let Some(place) = station.place() {
        assert!(
            place.latitude.degrees().abs() <= 90.0 && place.longitude.degrees().abs() <= 180.0,
            "a place is on the earth"
        );
    }
    let weather = station.weather().unwrap_or_default();
    let antenna = station
        .antenna()
        .and_then(|antenna| antenna.direction_degrees);
    let angles = [
        station.course_degrees(),
        weather.wind_direction_degrees,
        antenna,
    ];
    assert!(
        angles.into_iter().flatten().all(|degrees| degrees <= 360),
        "a direction is within a circle"
    );
    assert!(
        weather.humidity_percent.unwrap_or_default() <= 100,
        "a humidity is a part of 100"
    );
    assert!(
        station.position_ambiguity() <= 4,
        "a position has four digits to leave out"
    );
    assert!(
        !station.kind().to_string().is_empty(),
        "every type has a name"
    );
    let _heard = station.heard();
    let _altitude = station.altitude_meters();
    let _symbol = station.symbol();
    let _comment = station.position_comment();
    check_texts([
        Some(station.name()),
        Some(station.text()),
        station.sender(),
        station.first_digipeater(),
        station.last_digipeater(),
    ]);
}

fn check_message(record: &[u8; 128]) {
    let message = AprsMessage::from_bytes(*record);
    assert_eq!(message.to_bytes(), *record, "a message keeps every byte");
    assert!(
        !message.state().to_string().is_empty() && !message.kind().to_string().is_empty(),
        "every state and every kind has a name"
    );
    let _time = message.time();
    check_texts([
        Some(message.callsign()),
        Some(message.text()),
        message.number(),
        message.group(),
        None,
    ]);
}

fn check_texts(texts: [Option<String>; 5]) {
    assert!(
        texts
            .into_iter()
            .flatten()
            .all(|text| !text.contains(char::is_control)),
        "a text can be printed"
    );
}
