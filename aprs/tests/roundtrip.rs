//! Every report that a builder writes is read back, and so is every query.

use aprs::{
    AprsData, AprsFrameHeader, AprsPosition, AprsPositionlessWeatherReport, AprsQuery, AprsSymbol,
    AprsWeather, AprsWeatherTimestamp, BarometricPressure, CompressedPositionText, Course,
    DirectMessageAddressee, Fahrenheit, Humidity, Luminosity, MessageId, MessageText, MiceMessage,
    MiceReport, MiceSpeed, MiceStatusText, PositionReport, PositionReportText, QueryArea, Snowfall,
    StatusText, TelemetryAnalogValue, TelemetryBits, TelemetryComment, TelemetryReport,
    TelemetrySequence, ThreeDigitWeatherValue, Tocall, WeatherComment, WeatherReport,
    WindDirection,
};
use ax25_codec::{Ax25Address, Ax25Packet, DigipeaterPath};
use checked_newtype as _;
use nmea_codec::Position;
use proptest::option;
use proptest::prelude::{
    Just, Strategy, any, prop_assert, prop_assert_eq, prop_assume, prop_oneof, proptest,
};
use proptest::sample::select;
use proptest::test_runner::TestCaseError;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn to_test_err<E: std::fmt::Debug>(e: E) -> TestCaseError {
    TestCaseError::fail(format!("{e:?}"))
}

fn arb_address() -> impl Strategy<Value = Ax25Address> {
    ("[A-Z0-9]{1,6}", 0_u8..=15).prop_filter_map("an AX.25 address", |(callsign, ssid)| {
        Ax25Address::new(&callsign, ssid).ok()
    })
}

/// A position on the earth, but none that Mic-E cannot write: with a longitude
/// that rounds to 180 degrees.
fn arb_position() -> impl Strategy<Value = Position> {
    (-90.0..=90.0, -179.9..=179.9).prop_filter_map("a position", |(latitude, longitude)| {
        Position::new(latitude, longitude).ok()
    })
}

fn arb_message_text() -> impl Strategy<Value = MessageText> {
    "[ -~]{0,40}".prop_filter_map("a message text", |text| MessageText::new(&text).ok())
}

fn arb_addressee() -> impl Strategy<Value = DirectMessageAddressee> {
    "[A-Z0-9-]{3,9}".prop_filter_map("an addressee", |name| {
        DirectMessageAddressee::new(&name).ok()
    })
}

fn arb_message_id() -> impl Strategy<Value = MessageId> {
    "[A-Za-z0-9]{1,5}".prop_filter_map("a message identifier", |id| MessageId::new(&id).ok())
}

fn arb_status_text() -> impl Strategy<Value = StatusText> {
    "[ -~]{0,40}".prop_filter_map("a status text", |text| StatusText::new(&text).ok())
}

fn arb_three_digits() -> impl Strategy<Value = ThreeDigitWeatherValue> {
    (0..=ThreeDigitWeatherValue::MAX).prop_filter_map("a three-digit value", |value| {
        ThreeDigitWeatherValue::new(value).ok()
    })
}

/// A comment that does not begin like another measurement.
fn arb_weather_comment() -> impl Strategy<Value = WeatherComment> {
    "([ -~&&[^csgtrpPhbLl#]][ -~]{0,40})?"
        .prop_filter_map("a weather comment", |text| WeatherComment::new(&text).ok())
}

/// The measurements that a report can have in any order.
fn arb_measurements() -> impl Strategy<Value = Vec<String>> {
    (
        [0..=999_u16, 0..=999, 0..=999, 0..=999],
        0..=99_u8,
        0..=99_999_u32,
        "[Ll][0-9]{3}",
        "s([0-9]{3}|[0-9]\\.[0-9]|\\.[0-9]{2})",
    )
        .prop_map(
            |([rain_1h, rain_24h, rain_today, counter], humidity, pressure, luminosity, snow)| {
                vec![
                    format!("r{rain_1h:03}"),
                    format!("p{rain_24h:03}"),
                    format!("P{rain_today:03}"),
                    format!("#{counter:03}"),
                    format!("h{humidity:02}"),
                    format!("b{pressure:05}"),
                    luminosity,
                    snow,
                ]
            },
        )
}

fn arb_weather() -> impl Strategy<Value = AprsWeather> {
    let direction = (0..=WindDirection::MAX)
        .prop_filter_map("a wind direction", |value| WindDirection::new(value).ok());
    let temperature = (Fahrenheit::MIN..=Fahrenheit::MAX)
        .prop_filter_map("a temperature", |value| Fahrenheit::new(value).ok());
    let humidity = (Humidity::MIN..=Humidity::MAX)
        .prop_filter_map("a humidity", |value| Humidity::new(value).ok());
    let pressure = (0..=BarometricPressure::MAX)
        .prop_filter_map("a pressure", |value| BarometricPressure::new(value).ok());
    let luminosity =
        (0..=Luminosity::MAX).prop_filter_map("a luminosity", |value| Luminosity::new(value).ok());
    let snowfall = (Snowfall::MIN..=Snowfall::MAX)
        .prop_filter_map("a snowfall", |inches| Snowfall::new(inches).ok());
    (
        option::of(direction),
        option::of(arb_three_digits()),
        option::of(arb_three_digits()),
        option::of(temperature),
        [
            option::of(arb_three_digits()),
            option::of(arb_three_digits()),
            option::of(arb_three_digits()),
            option::of(arb_three_digits()),
        ],
        option::of(humidity),
        option::of(pressure),
        option::of(luminosity),
        option::of(snowfall),
    )
        .prop_map(
            |(
                direction,
                speed,
                gust,
                temperature,
                [rain_1h, rain_24h, rain_today, rain_counter],
                humidity,
                pressure,
                luminosity,
                snowfall,
            )| {
                let mut weather = AprsWeather::new();
                weather.set_wind_direction(direction);
                weather.set_wind_speed(speed);
                weather.set_wind_gust(gust);
                weather.set_temperature(temperature);
                weather.set_rain_1h(rain_1h);
                weather.set_rain_24h(rain_24h);
                weather.set_rain_since_midnight(rain_today);
                weather.set_humidity(humidity);
                weather.set_pressure(pressure);
                weather.set_luminosity(luminosity);
                weather.set_snowfall(snowfall);
                weather.set_rain_counter(rain_counter);
                weather
            },
        )
}

fn arb_query() -> impl Strategy<Value = AprsQuery> {
    let area = (arb_position(), 0..=QueryArea::MAX_RADIUS_MILES)
        .prop_filter_map("an area", |(center, radius)| {
            QueryArea::new(center, radius).ok()
        });
    prop_oneof![
        option::of(area).prop_flat_map(|area| {
            select(vec![
                AprsQuery::Stations(area.clone()),
                AprsQuery::Gateways(area.clone()),
                AprsQuery::WeatherStations(area),
            ])
        }),
        arb_address().prop_map(AprsQuery::Heard),
        select(vec![
            AprsQuery::HeardDirect,
            AprsQuery::Messages,
            AprsQuery::Objects,
            AprsQuery::Position,
            AprsQuery::Status,
            AprsQuery::Route,
            AprsQuery::Ping,
        ]),
    ]
}

/// A text without its `?`: one that has the form of a query, or any other.
fn arb_query_text() -> impl Strategy<Value = String> {
    let area = "( |-)?[0-9]{1,3}(\\.[0-9]{0,6})?,( |-)?[0-9]{1,3}(\\.[0-9]{0,6})?,[0-9]{1,5}";
    prop_oneof![
        (
            "(APRS|IGATE|WX|PING)\\??",
            prop_oneof![Just(String::new()), area]
        )
            .prop_map(|(stations, area)| stations + &area),
        "APRS[A-Z?][A-Z0-9 -]{0,9}",
        "[ -~]{0,40}",
    ]
}

fn header(source: Ax25Address) -> AprsFrameHeader {
    let tocall = Tocall::new("APZ001").unwrap_or_else(|_| unreachable!("APZ001 is a valid tocall"));
    AprsFrameHeader::new(source, tocall, DigipeaterPath::empty())
}

/// What another station reads from the bytes of the packet.
fn receive(packet: &Ax25Packet) -> Result<AprsData, Box<dyn std::error::Error>> {
    let received = Ax25Packet::from_bytes(&packet.to_bytes())?;
    assert_eq!(&received, packet, "the AX.25 codec changed the packet");
    Ok(AprsData::from_bytes_with_destination(
        received.information(),
        received.header.destination.callsign.as_str(),
    )?)
}

/// Checks that `data` is a report less than 14 meters away from `position`:
/// half a hundredth of a minute in both directions is 13.1 meters.
fn assert_position(data: AprsData, position: Position) -> Result<AprsPosition, TestCaseError> {
    let AprsData::Position(report) = data else {
        return Err(TestCaseError::fail(format!("no position: {data:?}")));
    };
    let distance = report.position().distance_km(position);
    prop_assert!(
        distance < 0.014,
        "{} is not {position}: {distance} km",
        report.position()
    );
    Ok(report)
}

proptest! {
    #[test]
    fn a_position_is_read_back(source in arb_address(), position in arb_position()) {
        let packet = header(source).position_report(&PositionReport {
            position,
            symbol: AprsSymbol::CAR,
            comment: PositionReportText::default(),
        });
        let _report = assert_position(receive(&packet).map_err(to_test_err)?, position)?;
    }

    #[test]
    fn a_compressed_position_is_read_back(
        source in arb_address(),
        position in arb_position(),
    ) {
        let packet = header(source).position_compressed(
            position,
            AprsSymbol::CAR,
            &CompressedPositionText::default(),
        );
        let _report = assert_position(receive(&packet).map_err(to_test_err)?, position)?;
    }

    #[test]
    fn a_mice_report_is_read_back(
        source in arb_address(),
        position in arb_position(),
        message in select(vec![
            MiceMessage::OffDuty,
            MiceMessage::EnRoute,
            MiceMessage::InService,
            MiceMessage::Returning,
            MiceMessage::Committed,
            MiceMessage::Special,
            MiceMessage::Priority,
            MiceMessage::Emergency,
        ]),
    ) {
        let packet = MiceReport::new(
            position,
            MiceSpeed::new(0).map_err(to_test_err)?,
            Course::new(0).map_err(to_test_err)?,
            AprsSymbol::CAR,
            MiceStatusText::default(),
        )
        .map_err(to_test_err)?
        .with_message(message)
        .to_packet(source, DigipeaterPath::empty());
        let report = assert_position(receive(&packet).map_err(to_test_err)?, position)?;
        prop_assert_eq!(report.mice_message(), Some(message), "message of the report");
    }

    #[test]
    fn a_weather_report_is_read_back(
        source in arb_address(),
        weather in arb_weather(),
        comment in arb_weather_comment(),
    ) {
        // `h100` is read as 100 percent, and not as 10 and the comment `0`.
        prop_assume!(
            weather.humidity().map(Humidity::percent) != Some(10)
                || weather.pressure().is_some()
                || !comment.as_str().starts_with('0')
        );
        let report = WeatherReport {
            timestamp: AprsWeatherTimestamp::month_day_hour_minute_utc(10, 9, 23, 45)
                .map_err(to_test_err)?,
            weather,
            comment,
        };
        let data = receive(&header(source).weather(&report)).map_err(to_test_err)?;
        let AprsData::PositionlessWeather(received) = data else {
            return Err(TestCaseError::fail(format!("no weather: {data:?}")));
        };
        prop_assert_eq!(received.timestamp(), report.timestamp, "time");
        prop_assert_eq!(received.weather(), &report.weather, "weather");
        prop_assert_eq!(received.comment(), report.comment.as_str(), "comment");
    }

    #[test]
    fn the_order_of_measurements_does_not_matter(
        (in_order, shuffled) in arb_measurements()
            .prop_flat_map(|fields| (Just(fields.clone()), Just(fields).prop_shuffle())),
    ) {
        let read = |fields: Vec<String>| {
            let text = format!("_10092345c220s004g005t-07{}Garden", fields.concat());
            AprsPositionlessWeatherReport::from_bytes(text.as_bytes()).map_err(to_test_err)
        };
        let report = read(shuffled)?;
        prop_assert_eq!(report.comment(), "Garden", "comment");
        prop_assert_eq!(report, read(in_order)?, "the same fields in order");
    }

    #[test]
    fn a_telemetry_report_is_read_back(
        source in arb_address(),
        sequence in 0..=TelemetrySequence::MAX,
        analog in [
            0..=TelemetryAnalogValue::MAX,
            0..=TelemetryAnalogValue::MAX,
            0..=TelemetryAnalogValue::MAX,
            0..=TelemetryAnalogValue::MAX,
            0..=TelemetryAnalogValue::MAX,
        ],
        digital in any::<u8>(),
        comment in "[ -~]{0,20}",
    ) {
        let [a1, a2, a3, a4, a5] = analog.map(TelemetryAnalogValue::new);
        let report = TelemetryReport {
            sequence: TelemetrySequence::new(sequence).map_err(to_test_err)?,
            analog: [
                a1.map_err(to_test_err)?,
                a2.map_err(to_test_err)?,
                a3.map_err(to_test_err)?,
                a4.map_err(to_test_err)?,
                a5.map_err(to_test_err)?,
            ],
            digital: TelemetryBits::new(digital),
            comment: TelemetryComment::new(&comment).map_err(to_test_err)?,
        };
        let data = receive(&header(source).telemetry(&report)).map_err(to_test_err)?;
        let AprsData::Telemetry(received) = data else {
            return Err(TestCaseError::fail(format!("no telemetry: {data:?}")));
        };
        prop_assert_eq!(received.sequence(), Some(sequence.into()), "number");
        prop_assert_eq!(received.analog(), analog.map(|value| Some(value.into())), "readings");
        let bits = received
            .digital()
            .into_iter()
            .try_fold(0, |bits: u8, channel| Some(bits << 1 | u8::from(channel?)));
        prop_assert_eq!(bits, Some(digital), "digital channels");
        prop_assert_eq!(received.comment(), comment, "comment");
    }

    #[test]
    fn a_message_is_read_back(
        source in arb_address(),
        addressee in arb_addressee(),
        text in arb_message_text(),
        id in option::of(arb_message_id()),
    ) {
        let packet = header(source).message(&addressee, &text, id.as_ref());
        let data = receive(&packet).map_err(to_test_err)?;
        let AprsData::Message(message) = data else {
            return Err(TestCaseError::fail(format!("no message: {data:?}")));
        };
        prop_assert_eq!(message.addressee().as_str(), addressee.as_str(), "addressee");
        prop_assert_eq!(message.text(), text.as_str(), "text");
        prop_assert_eq!(message.message_id(), id.as_ref(), "message ID");
    }

    #[test]
    fn a_query_is_read_back(query in arb_query()) {
        let text = query.to_string();
        prop_assert_eq!(
            AprsQuery::from_bytes(text.as_bytes()).map_err(to_test_err)?,
            query,
            "{}",
            text
        );
    }

    #[test]
    fn a_query_is_written_as_it_was_read(text in arb_query_text()) {
        let text = format!("?{text}");
        let query = AprsQuery::from_bytes(text.as_bytes()).map_err(to_test_err)?;
        prop_assert_eq!(query.to_string(), text.trim_end(), "{:?}", query);
    }

    /// A status text that begins with a timestamp or with a grid locator and a
    /// symbol is read as such.
    #[test]
    fn a_status_text_is_read_back(
        source in arb_address(),
        text in arb_status_text(),
    ) {
        let packet = header(source).status(&text);
        let data = receive(&packet).map_err(to_test_err)?;
        let AprsData::Status(status) = data else {
            return Err(TestCaseError::fail(format!("no status: {data:?}")));
        };
        if status.timestamp().is_none() && status.grid_locator().is_none() {
            prop_assert_eq!(status.text(), text.as_str().trim_end(), "status text");
        }
    }
}

#[test]
fn a_status_text_keeps_its_leading_spaces() -> TestResult {
    let packet = header(Ax25Address::new("A", 0)?).status(&StatusText::new(" A")?);
    let data = receive(&packet)?;
    let AprsData::Status(status) = data else {
        return Err(format!("no status: {data:?}").into());
    };
    assert_eq!(status.text(), " A", "{status:?}");
    Ok(())
}
