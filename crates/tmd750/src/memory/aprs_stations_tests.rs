//! Stored stations: the fields of a record, and the order of the list.

use super::super::configuration::fixture;
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Record = [u8; APRS_STATION_RECORD_SIZE];

/// The record of a station that sent a status text without any text, with `parts`
/// at their offsets.
fn record(parts: &[(usize, &[u8])]) -> Result<Record, Box<dyn std::error::Error>> {
    let mut record = [0; APRS_STATION_RECORD_SIZE];
    let nothing: [(usize, &[u8]); 7] = [
        (0, b"W1AW"),
        (15, &[0xFF, 0x41, 0x42, 0x0F, 0x00, 0xFF, 0xFF, 0xFF, 0xFF]),
        (
            24,
            &[0xFF, 0xFF, 0xE9, 0x03, 0xE9, 0x03, 0xFF, 0xFF, 0xFF, 0xFF],
        ),
        (34, &[0x61, 0xEA, 0xFF, 0x02, 0x40, 0x00]),
        (42, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF1]),
        (48, &[0xFF; 8]),
        (179, &[0xFF]),
    ];
    for (offset, bytes) in nothing.iter().chain(parts) {
        let field = record.get_mut(*offset..offset + bytes.len());
        field.ok_or("a field of the record")?.copy_from_slice(bytes);
    }
    Ok(record)
}

fn station(parts: &[(usize, &[u8])]) -> Result<AprsStation, Box<dyn std::error::Error>> {
    Ok(AprsStation::from_bytes(record(parts)?))
}

/// A memory whose slot `n` holds the station `S<n>`, with these first rows.
fn memory(rows: &[u8]) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::whole(0xFF)?;
    for slot in 0..100_u8 {
        let name = format!("S{slot}\0\0");
        let address = RECORDS.start() + 256 * u32::from(slot);
        memory.put(address, &record(&[(0, name.as_bytes())])?)?;
    }
    memory.put(ORDER.start(), rows)?;
    Ok(memory)
}

fn names(stations: &AprsStations) -> Vec<String> {
    stations.iter().map(AprsStation::name).collect()
}

#[test]
fn each_field_of_a_station_is_read_from_its_place() -> TestResult {
    let station = station(&[
        (0, b"W1AW-15"),
        (9, &[26, 12, 25, 14, 30, 59]),
        (15, &[8]),
        (16, &(-30_i32).to_le_bytes()),
        (20, &88_u16.to_le_bytes()),
        (22, &36_u16.to_le_bytes()),
        (26, &7_u16.to_le_bytes()),
        (28, &(-12_i16).to_le_bytes()),
        (30, &270_u16.to_le_bytes()),
        (32, &15_u16.to_le_bytes()),
        (34, &10_132_u16.to_le_bytes()),
        (36, &[55]),
        (37, &[0x07]),
        (40, b"/>"),
        (42, b"7264"),
        (46, &[1]),
        (47, &[0xF8]),
        (48, &[49, 3, 0x88, 0x13]),
        (52, &[72, 1, 0x4C, 0x1D]),
        (56, b"hello"),
        (98, b"W1ABC-1"),
        (161, b"W1ABC-2"),
        (170, b"W1ABC-3"),
    ])?;
    assert_eq!(station.name(), "W1AW-15");
    let heard = station.heard().ok_or("the clock was set")?;
    assert_eq!(heard.to_string(), "2026-12-25 14:30:59");
    assert_eq!(station.position_comment(), Some(PositionComment::Custom(1)));
    assert_eq!(station.altitude_meters(), Some(-30));
    assert_eq!(station.course_degrees(), Some(88));
    assert_eq!(station.speed_knots(), Some(36));
    let weather = StationWeather {
        wind_direction_degrees: Some(270),
        wind_speed_mph: Some(15),
        temperature_fahrenheit: Some(-12),
        rain_hundredths_inch: Some(7),
        humidity_percent: Some(55),
        pressure_tenths_hpa: Some(10_132),
    };
    assert_eq!(station.weather(), Some(weather));
    assert_eq!(station.kind(), StationKind::Moving);
    assert_eq!(station.symbol(), Some(PositionSymbol::new(b'/', b'>')?));
    let antenna = StationAntenna {
        power_watts: 49,
        height_feet: 40,
        gain_db: 6,
        direction_degrees: Some(180),
    };
    assert_eq!(station.antenna(), Some(antenna));
    assert_eq!(station.position_ambiguity(), 1);
    let place = station.place().ok_or("a position")?;
    assert_eq!(place.to_string(), "N 49\u{b0}03.5000' W 72\u{b0}01.7500'");
    assert_eq!(station.text(), "hello");
    assert_eq!(station.first_digipeater().as_deref(), Some("W1ABC-1"));
    assert_eq!(station.last_digipeater().as_deref(), Some("W1ABC-2"));
    assert_eq!(station.sender().as_deref(), Some("W1ABC-3"));
    Ok(())
}

#[test]
fn what_a_station_did_not_send_is_none() -> TestResult {
    let station = station(&[])?;
    assert_eq!(station.name(), "W1AW");
    assert_eq!(station.kind(), StationKind::Status);
    assert_eq!(station.heard(), None, "the clock was not set");
    assert_eq!(station.position_comment(), None);
    assert_eq!(station.altitude_meters(), None);
    assert_eq!(station.course_degrees(), None);
    assert_eq!(station.speed_knots(), None);
    assert_eq!(station.weather(), None);
    assert_eq!(station.symbol(), None);
    assert_eq!(station.antenna(), None);
    assert_eq!(station.position_ambiguity(), 0);
    assert_eq!(station.place(), None);
    assert_eq!(station.text(), "");
    assert_eq!(station.first_digipeater(), None);
    assert_eq!(station.last_digipeater(), None);
    assert_eq!(station.sender(), None);
    Ok(())
}

#[test]
fn one_value_of_the_weather_does_not_need_the_others() -> TestResult {
    let warm = station(&[(28, &77_i16.to_le_bytes())])?;
    let weather = StationWeather {
        temperature_fahrenheit: Some(77),
        ..StationWeather::default()
    };
    assert_eq!(warm.weather(), Some(weather));
    let calm = station(&[(32, &[0, 0])])?;
    let wind = calm.weather().and_then(|weather| weather.wind_speed_mph);
    assert_eq!(wind, Some(0), "no wind is a value");
    Ok(())
}

#[test]
fn the_digits_of_an_antenna_have_the_meaning_that_aprs_gives_them() -> TestResult {
    for (digits, power_watts, height_feet, gain_db, direction_degrees) in [
        (b"0000", 0, 10, 0, None),
        (b"5132", 25, 20, 3, Some(90)),
        (b"9998", 81, 5120, 9, Some(360)),
    ] {
        let antenna = StationAntenna {
            power_watts,
            height_feet,
            gain_db,
            direction_degrees,
        };
        let station = station(&[(42, digits)])?;
        assert_eq!(station.antenna(), Some(antenna), "{digits:?}");
    }
    for digits in [b"5139", b"513 ", b":132", b"5\xFF32"] {
        assert_eq!(station(&[(42, digits)])?.antenna(), None, "{digits:?}");
    }
    Ok(())
}

#[test]
fn a_type_is_shown_in_the_words_of_the_radio() -> TestResult {
    for (stored, shown) in [
        (0x01, "ID"),
        (0x02, "Status"),
        (0x03, "Fixed"),
        (0x04, "Fixed"),
        (0x05, "Object"),
        (0x06, "WX"),
        (0x07, "Moving"),
        (0x08, "MicE"),
        (0x0B, "TH-D74"),
        (0x0E, "GOOD/GLL"),
        (0x13, "LAST/RMC"),
        (0x16, "Item"),
        (0x19, "Killed Object"),
        (0x1A, "Killed Item"),
        (0x2F, "TM-D750"),
        (0x30, "type 0x30"),
        (0x80, "Kenwood handheld code 0"),
        (0x89, "Kenwood mobile code 4"),
        (0x8E, "Yaesu code 4"),
        (0x8F, "type 0x8F"),
        (0xFF, "type 0xFF"),
    ] {
        let kind = station(&[(37, &[stored])])?.kind();
        assert_eq!(kind.to_string(), shown, "{stored:#04X}");
    }
    Ok(())
}

#[test]
fn a_position_comment_has_the_text_of_the_setting() -> TestResult {
    let setting = crate::Setting::AprsPositionComment;
    for stored in 0..=14 {
        let station = station(&[(15, &[stored])])?;
        let comment = station.position_comment().ok_or("a comment")?;
        let value = setting.to(&*comment.to_string());
        assert!(
            value.is_ok() || comment == PositionComment::Emergency,
            "{comment} is a value of the setting: {value:?}"
        );
    }
    assert_eq!(station(&[(15, &[15])])?.position_comment(), None);
    Ok(())
}

#[test]
fn a_record_with_any_bytes_can_be_read() {
    for byte in [0x00, 0x7F, 0x80, 0xFE, 0xFF] {
        let station = AprsStation::from_bytes([byte; APRS_STATION_RECORD_SIZE]);
        assert_eq!(station.to_bytes(), [byte; APRS_STATION_RECORD_SIZE]);
        let shown = format!("{station:?} {} {:?}", station.kind(), station.weather());
        assert!(!shown.is_empty(), "{byte:#04X}");
        let fields = (station.sender(), station.symbol(), station.antenna());
        assert_eq!(fields.2, None, "{byte:#04X}: {fields:?}");
    }
}

#[test]
fn stations_come_in_the_order_of_the_list() -> TestResult {
    let mut stored = memory(&[99, 0, 7])?;
    let before = stored.clone();
    let stations = AprsStations::read(&stored)?;
    assert_eq!(names(&stations), ["S99", "S0", "S7"]);
    assert_eq!(stations.len(), 3);
    assert_eq!(
        stations.get(1).map(AprsStation::name).as_deref(),
        Some("S0")
    );
    assert_eq!(stations.get(3), None, "there are three");
    assert_eq!(stations.unreadable(), []);
    stations.store(&mut stored)?;
    assert!(stored == before, "an unchanged list alters no byte");
    let nothing = AprsStations::read(&fixture::whole(0xFF)?)?;
    assert_eq!(nothing, AprsStations::default(), "a new radio has none");
    assert!(nothing.is_empty(), "{nothing:?}");
    let error = AprsStations::read(&fixture::standard(0xFF)?);
    let region = ORDER;
    assert_eq!(error, Err(NotRead { region }), "a backup has no stations");
    Ok(())
}

#[test]
fn a_row_that_names_no_station_is_shown_and_kept() -> TestResult {
    let rows = [5, 100, 0xFF, 5, 6, 0xFE];
    let mut stored = memory(&rows)?;
    let before = stored.clone();
    let mut stations = AprsStations::read(&stored)?;
    assert_eq!(names(&stations), ["S5", "S6"], "the others are not hidden");
    let rows: Vec<String> = stations
        .unreadable()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        rows,
        [
            "row 1 names slot 100, which there is not",
            "row 3 names slot 5 again",
            "row 5 names slot 254, which there is not"
        ]
    );
    stations.store(&mut stored)?;
    assert!(stored == before, "an unchanged list alters no byte");
    assert_eq!(
        stations.remove(0).map(|station| station.name()).as_deref(),
        Some("S5")
    );
    stations.store(&mut stored)?;
    let mut expected = before;
    expected.put(ORDER.start(), &[6, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?;
    assert!(stored == expected, "a changed list has only its stations");
    Ok(())
}

#[test]
fn taking_stations_out_changes_only_the_order() -> TestResult {
    let mut stored = memory(&[2, 1, 0])?;
    let mut expected = stored.clone();
    let mut stations = AprsStations::read(&stored)?;
    let middle = stations.remove(1).ok_or("the second station")?;
    assert_eq!(middle.name(), "S1");
    assert_eq!(stations.remove(2), None, "two are left");
    stations.store(&mut stored)?;
    expected.put(ORDER.start(), &[2, 0, 0xFF])?;
    assert!(stored == expected, "the record stays in its slot");
    stations.clear();
    stations.store(&mut stored)?;
    expected.put(ORDER.start(), &[0xFF, 0xFF])?;
    assert!(stored == expected, "no row is left");
    Ok(())
}

#[test]
fn a_list_goes_into_another_memory_with_its_records() -> TestResult {
    let stations = AprsStations::read(&memory(&[3, 4])?)?;
    let mut empty = fixture::whole(0)?;
    empty.put(ORDER.start(), &[0xFF; 100])?;
    stations.store(&mut empty)?;
    assert_eq!(AprsStations::read(&empty)?, stations);
    let mut expected = fixture::whole(0)?;
    expected.put(ORDER.start(), &[0xFF; 100])?;
    expected.put(ORDER.start(), &[3, 4])?;
    expected.put(RECORDS.start() + 3 * 256, &record(&[(0, b"S3\0\0")])?)?;
    expected.put(RECORDS.start() + 4 * 256, &record(&[(0, b"S4\0\0")])?)?;
    assert!(empty == expected, "the other slots stay");
    Ok(())
}
