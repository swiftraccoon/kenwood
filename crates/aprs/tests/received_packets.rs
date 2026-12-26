//! Packets as other stations send them, with other callsigns and places.

use aprs::{
    AprsData, AprsPosition, AprsSymbol, BarometricPressure, BulletinNumber, Course, Fahrenheit,
    Humidity, MessageKind, MiceTelemetry, Snowfall, Speed, ThreeDigitWeatherValue, WindDirection,
};
use ax25_codec::Ax25Packet;
use checked_newtype as _;
use nmea_codec::Position;
use proptest as _;
use thiserror as _;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn read(packet: &[u8]) -> TestResult<AprsData> {
    let packet = Ax25Packet::from_text(packet)?;
    Ok(AprsData::from_bytes_with_destination(
        packet.information(),
        packet.header.destination.callsign.as_str(),
    )?)
}

fn read_position(packet: &[u8]) -> TestResult<AprsPosition> {
    match read(packet)? {
        AprsData::Position(position) => Ok(position),
        other => Err(format!("no position: {other:?}").into()),
    }
}

/// The text with which a report ends.
fn free_text(data: &AprsData) -> Option<&str> {
    match data {
        AprsData::Message(message) => Some(message.text()),
        AprsData::Status(status) => Some(status.text()),
        AprsData::PositionlessWeather(report) => Some(report.comment()),
        AprsData::Telemetry(report) => Some(report.comment()),
        other => other.position_report().map(AprsPosition::comment),
    }
}

#[test]
fn no_report_is_refused_for_the_bytes_of_its_text() -> TestResult {
    for start in [
        b"N0CALL>APK005:!4903.50N/07201.75W-".as_slice(),
        b"N0CALL>APK005:@092345z/5L!!<*e7> sT",
        b"N0CALL>SUQU5P:`}I:(((>/",
        b"N0CALL>APK005:;OBJECT   *092345z4903.50N/07201.75W-",
        b"N0CALL>APK005:)ITEM!4903.50N/07201.75W-",
        b"N0CALL>APK005::W1AW     :",
        b"N0CALL>APK005::BLN1     :",
        b"N0CALL>APK005:>",
        b"N0CALL>APK005:>092345z",
        b"N0CALL>APK005:_01011234c...s...g...t...",
        b"N0CALL>APK005:T#005,199,000,255,073,123,01101001",
    ] {
        for (text, expected) in [
            ("Grüße 73".as_bytes(), "Grüße 73"),
            // The same in Latin-1.
            (b"Gr\xFC\xDFe 73", "Gr\u{FFFD}\u{FFFD}e 73"),
            (b"A bell\x07 rings", "A bell\u{FFFD} rings"),
        ] {
            let packet = [start, text].concat();
            let data =
                read(&packet).map_err(|error| format!("{}: {error}", packet.escape_ascii()))?;
            assert_eq!(free_text(&data), Some(expected), "{data:?}");
        }
    }
    Ok(())
}

#[test]
fn a_line_end_is_no_part_of_a_report() -> TestResult {
    for packet in [
        b"N0CALL>APK005:!4903.50N/07201.75W-".as_slice(),
        b"N0CALL>APK005:!4903.50N/07201.75W>088/036Mobile",
        b"N0CALL>APK005:!4903.50N/07201.75W_220/004g005t077",
        b"N0CALL>APK005:=/5L!!<*e7>7P[",
        b"N0CALL>APK005:;OBJECT   *092345z4903.50N/07201.75W-",
        b"N0CALL>APK005:)ITEM!4903.50N/07201.75W-Here",
        b"N0CALL>SUQU5P:`}I:(((>/",
        b"N0CALL>SUQU5P:`}I:(((>/`Mobile_0",
        b"N0CALL>SUQU5P:`}I:(((>/`00fF",
        b"N0CALL>SUQU5P:`}I:(((>/'00017f80FF",
        // Five values, of which the last is that of a carriage return.
        b"N0CALL>SUQU5P:`}I:(((>/\x1D\x01\x02\x03\x04\r",
        b"N0CALL>APK005::W1AW     :Hello{12",
        b"N0CALL>APK005::W1AW     :ack12",
        b"N0CALL>APK005::W1AW     :?APRSP",
        b"N0CALL>APK005::BLN1     :Net at 20:00",
        b"N0CALL>APK005:>",
        b"N0CALL>APK005:>Monitoring",
        b"N0CALL>APK005:>IO91SX/G",
        b"N0CALL>APK005:_01011234c...s...g...t...",
        b"N0CALL>APK005:T#005,199,000,255,073,123,01101001",
        b"N0CALL>APK005:?APRS?",
        b"N0CALL>APK005:[IO91SX",
        b"N0CALL>APK005:$ULTW0031003702CE0069",
        b"N0CALL>APK005:<IGATE,MSG_CNT=43",
    ] {
        let expected = read(packet)?;
        for line_end in [b"\r".as_slice(), b"\n", b"\r\n"] {
            let packet = [packet, line_end].concat();
            let data =
                read(&packet).map_err(|error| format!("{}: {error}", packet.escape_ascii()))?;
            assert_eq!(data, expected, "{}", packet.escape_ascii());
        }
    }
    let AprsData::Position(report) = read(b"N0CALL>SUQU5P:`}I:(((>/\x1D\x01\x02\x03\x04\r")? else {
        return Err("no position".into());
    };
    assert_eq!(
        report.mice_telemetry(),
        Some(MiceTelemetry::BinaryFive([1, 2, 3, 4, b'\r'])),
        "{report:?}"
    );
    Ok(())
}

#[test]
fn a_mobile_station_sends_course_speed_and_altitude() -> TestResult {
    let position = read_position(
        b"N0CALL>APK005,WIDE1,WIDE2:!3515.00N/09745.00W>088/015/A=001234Test beacon",
    )?;
    assert_eq!(
        position.position(),
        Position::new(35.25, -97.75)?,
        "{position:?}"
    );
    assert_eq!(position.course(), Some(Course::new(88)?), "{position:?}");
    assert_eq!(
        position.speed(),
        Some(Speed::from_knots(15.0)?),
        "{position:?}"
    );
    assert_eq!(
        position.extensions().altitude_feet(),
        Some(1234),
        "{position:?}"
    );
    assert!(position.comment().contains("Test beacon"), "{position:?}");
    Ok(())
}

#[test]
fn a_weather_station_sends_its_measurements_behind_the_position() -> TestResult {
    let position =
        read_position(b"WX1STA>APK005:!3515.00N/09745.00W_090/010g020t072r001p005P010h55b10135")?;
    assert_eq!(
        position.symbol(),
        AprsSymbol::from_chars('/', '_')?,
        "{position:?}"
    );
    let weather = position.weather().ok_or("no weather")?;
    assert_eq!(
        weather.wind_direction().map(WindDirection::degrees),
        Some(90),
        "{weather:?}"
    );
    assert_eq!(
        weather.wind_speed().map(ThreeDigitWeatherValue::value),
        Some(10),
        "{weather:?}"
    );
    assert_eq!(
        weather.wind_gust().map(ThreeDigitWeatherValue::value),
        Some(20),
        "{weather:?}"
    );
    assert_eq!(
        weather.temperature().map(Fahrenheit::get),
        Some(72),
        "{weather:?}"
    );
    assert_eq!(
        weather.humidity().map(Humidity::percent),
        Some(55),
        "{weather:?}"
    );
    assert_eq!(
        weather.pressure().map(BarometricPressure::tenths_hpa),
        Some(10_135),
        "{weather:?}"
    );
    Ok(())
}

#[test]
fn every_report_with_weather_has_the_same_measurements() -> TestResult {
    let measurements = "g005t028s1.5h90b09900r001GardenWX";
    let wind = "088/042";
    let compressed_wind = "7P[";
    let expected = read(format!("WX1STA>APK005:_01011234c088s042{measurements}").as_bytes())?;
    let AprsData::PositionlessWeather(expected) = expected else {
        return Err(format!("no weather: {expected:?}").into());
    };
    assert_eq!(expected.comment(), "GardenWX", "{expected:?}");
    let weather = expected.weather();
    assert_eq!(
        weather.snowfall().map(Snowfall::inches),
        Some(1.5),
        "{weather:?}"
    );
    assert_eq!(
        weather.rain_1h().map(ThreeDigitWeatherValue::value),
        Some(1),
        "{weather:?}"
    );
    for report in [
        format!("!4903.50N/07201.75W_{wind}"),
        format!("@092345z4903.50N/07201.75W_{wind}"),
        format!("=/5L!!<*e7_{compressed_wind}"),
        format!("/092345z/5L!!<*e7_{compressed_wind}"),
        format!(";STATION  *092345z4903.50N/07201.75W_{wind}"),
        format!(")STATION!4903.50N/07201.75W_{wind}"),
    ] {
        let data = read(format!("WX1STA>APK005:{report}{measurements}").as_bytes())?;
        let position = data.position_report().ok_or("no position")?;
        assert_eq!(position.weather(), Some(weather), "{report}");
    }
    Ok(())
}

#[test]
fn a_bulletin_is_a_message_to_a_bulletin_number() -> TestResult {
    let data = read(b"N0CALL>APK005::BLN1     :Net tonight at 8 PM on 146.52")?;
    let AprsData::Message(message) = data else {
        return Err(format!("no message: {data:?}").into());
    };
    let number = BulletinNumber::new(1)?;
    assert_eq!(
        message.kind(),
        MessageKind::Bulletin { number },
        "{message:?}"
    );
    Ok(())
}

#[test]
fn an_object_has_a_name_a_state_and_a_timestamp() -> TestResult {
    let data = read(b"N0CALL>APK005:;EVENT    *092345z3515.00N/09745.00W>Run marathon")?;
    let AprsData::Object(object) = data else {
        return Err(format!("no object: {data:?}").into());
    };
    assert_eq!(object.name.as_str(), "EVENT", "{object:?}");
    assert!(object.state.is_live(), "{object:?}");
    assert_eq!(object.timestamp.to_string(), "092345z", "{object:?}");
    assert_eq!(
        object.report.position(),
        Position::new(35.25, -97.75)?,
        "{object:?}"
    );
    assert_eq!(object.report.comment(), "Run marathon", "{object:?}");
    Ok(())
}

#[test]
fn telemetry_has_a_sequence_five_values_and_eight_bits() -> TestResult {
    let data = read(b"N0CALL>APK005:T#042,123,45.6,-7,012,3450,10101010")?;
    let AprsData::Telemetry(telemetry) = data else {
        return Err(format!("no telemetry: {data:?}").into());
    };
    assert_eq!(telemetry.sequence(), Some(42), "{telemetry:?}");
    assert_eq!(
        telemetry.analog(),
        [123.0, 45.6, -7.0, 12.0, 3450.0].map(Some),
        "{telemetry:?}"
    );
    assert_eq!(
        telemetry.digital(),
        [true, false, true, false, true, false, true, false].map(Some),
        "{telemetry:?}"
    );
    Ok(())
}

#[test]
fn an_igate_forwards_a_packet_from_the_internet() -> TestResult {
    let data =
        read(b"N0CALL>APK005:}W1AW>APK005,TCPIP,N0CALL*:!4903.50N/07201.75W-From the internet")?;
    let AprsData::ThirdParty(packet) = data else {
        return Err(format!("no third-party packet: {data:?}").into());
    };
    assert_eq!(packet.source, "W1AW", "{packet:?}");
    assert_eq!(packet.path, ["TCPIP", "N0CALL*"], "{packet:?}");
    let data = AprsData::from_bytes_with_destination(&packet.information, &packet.destination)?;
    let position = data.position_report().ok_or("no position")?;
    assert_eq!(position.comment(), "From the internet", "{position:?}");
    Ok(())
}

#[test]
fn a_station_sends_only_its_grid_square() -> TestResult {
    let data = read(b"N0CALL>APK005:[EM13qc")?;
    let AprsData::Grid(grid) = data else {
        return Err(format!("no grid square: {data:?}").into());
    };
    assert_eq!(grid.as_str(), "EM13qc", "{grid:?}");
    Ok(())
}
