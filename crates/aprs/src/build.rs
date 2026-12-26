//! The packets that a station sends.

use ax25_codec::{
    Ax25Address, Ax25Header, Ax25Packet, Callsign, CommandResponse, DigipeaterPath, Ssid,
};
use nmea_codec::Position;

use crate::coordinates::{Angle, compressed, uncompressed};
use crate::message::{BulletinAddressee, DirectMessageAddressee};
use crate::reports::{
    AprsFrameHeader, ItemReport, MiceReport, ObjectReport, PositionReport, TelemetryReport,
    WeatherReport,
};
use crate::status::AprsStatusTimestamp;
use crate::telemetry::{
    TelemetryBits, TelemetryEquationCoefficients, TelemetryLabels, TelemetryProjectTitle,
};
use crate::text::{
    BulletinText, CompressedPositionText, MessageAddressee, MessageText, StatusText,
    TimestampedStatusText,
};
use crate::units::{AprsSymbol, MessageId, SymbolTable};
use crate::weather::AprsWeather;

impl AprsFrameHeader {
    fn into_packet(self, information: Vec<u8>) -> Ax25Packet {
        Ax25Packet::ui(
            Ax25Header {
                source: self.source,
                destination: Ax25Address {
                    callsign: self.tocall.into(),
                    ssid: Ssid::ZERO,
                },
                digipeaters: self.path,
                command_response: CommandResponse::Command,
            },
            information,
        )
    }
}

impl PositionReport {
    /// The position, symbol and text, with which every report in degrees and
    /// minutes ends.
    pub(crate) fn body(&self) -> String {
        uncompressed(self.position, self.symbol) + self.comment.as_str()
    }
}

impl AprsFrameHeader {
    /// Make a position report in degrees and minutes, without a time.
    #[must_use]
    pub fn position_report(self, report: &PositionReport) -> Ax25Packet {
        self.into_packet(format!("!{}", report.body()).into_bytes())
    }
}

impl AprsFrameHeader {
    /// Make a message to a station. The station acknowledges one with an ID.
    ///
    /// An [`AprsMessenger`](crate::AprsMessenger) chooses the ID, sends the
    /// message again and waits for the acknowledgement.
    #[must_use]
    pub fn message(
        self,
        addressee: &DirectMessageAddressee,
        text: &MessageText,
        message_id: Option<&MessageId>,
    ) -> Ax25Packet {
        self.message_packet_fields(
            addressee.addressee(),
            text.as_str(),
            message_id.map(MessageId::as_str),
        )
    }

    /// Make a bulletin or an announcement. Nobody acknowledges it.
    ///
    /// ```
    /// use aprs::{AprsFrameHeader, standard_path};
    ///
    /// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
    /// let packet = header.bulletin(&"BLN1".parse()?, &"Net at 19:00 UTC".parse()?);
    /// assert_eq!(packet.information(), b":BLN1     :Net at 19:00 UTC");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn bulletin(self, addressee: &BulletinAddressee, text: &BulletinText) -> Ax25Packet {
        self.message_packet_fields(addressee.addressee(), text.as_str(), None)
    }

    /// Make a message of texts that their types have checked.
    fn message_packet_fields(
        self,
        addressee: &MessageAddressee,
        text: &str,
        message_id: Option<&str>,
    ) -> Ax25Packet {
        let padded_addressee = format!("{:<9}", addressee.as_str());

        let info = message_id.map_or_else(
            || format!(":{padded_addressee}:{text}"),
            |id| format!(":{padded_addressee}:{text}{{{id}"),
        );

        self.into_packet(info.into_bytes())
    }
}

impl AprsFrameHeader {
    /// Make an object report.
    #[must_use]
    pub fn object(self, object: &ObjectReport) -> Ax25Packet {
        let info = format!(
            ";{:<9}{}{}{}",
            object.name.as_str(),
            if object.state.is_live() { '*' } else { '_' },
            object.timestamp,
            object.report.body(),
        );
        self.into_packet(info.into_bytes())
    }
}

impl AprsFrameHeader {
    /// Make an item report.
    #[must_use]
    pub fn item(self, item: &ItemReport) -> Ax25Packet {
        let info = format!(
            "){}{}{}",
            item.name.as_str(),
            if item.state.is_live() { '!' } else { '_' },
            item.report.body(),
        );
        self.into_packet(info.into_bytes())
    }
}

/// Write what stands behind the direction and speed of the wind in both kinds
/// of weather reports: always the gust and the temperature, the others only
/// when they are known.
fn write_weather_tail(info: &mut String, weather: &AprsWeather) {
    use std::fmt::Write as _;

    let gust = weather
        .wind_gust()
        .map_or_else(|| "...".to_owned(), |value| format!("{:03}", value.value()));
    let _ = write!(info, "g{gust}");
    let temperature = weather
        .temperature()
        .map_or_else(|| "...".to_owned(), |value| format!("{:03}", value.get()));
    let _ = write!(info, "t{temperature}");
    if let Some(rain) = weather.rain_1h() {
        let _ = write!(info, "r{:03}", rain.value());
    }
    if let Some(rain) = weather.rain_24h() {
        let _ = write!(info, "p{:03}", rain.value());
    }
    if let Some(rain) = weather.rain_since_midnight() {
        let _ = write!(info, "P{:03}", rain.value());
    }
    if let Some(humidity) = weather.humidity() {
        let humidity = humidity.percent();
        let hum_val = if humidity == 100 { 0 } else { humidity };
        let _ = write!(info, "h{hum_val:02}");
    }
    if let Some(pressure) = weather.pressure() {
        let _ = write!(info, "b{:05}", pressure.tenths_hpa());
    }
    if let Some(luminosity) = weather.luminosity() {
        let watts = luminosity.watts_per_square_meter();
        if watts < 1_000 {
            let _ = write!(info, "L{watts:03}");
        } else {
            let _ = write!(info, "l{:03}", watts - 1_000);
        }
    }
    if let Some(snowfall) = weather.snowfall() {
        let _ = write!(info, "s{snowfall}");
    }
    if let Some(counter) = weather.rain_counter() {
        let _ = write!(info, "#{:03}", counter.value());
    }
}

impl AprsFrameHeader {
    /// Make a weather report with a position, as most weather stations send it.
    /// Its symbol is that of a weather station (`_`) in `symbol_table`.
    ///
    /// Wind direction, wind speed, gust and temperature are always in the
    /// packet, as dots when they are not known. A receiver reads them with
    /// [`AprsPosition::weather`](crate::AprsPosition::weather).
    #[must_use]
    pub fn position_weather(
        self,
        position: Position,
        symbol_table: SymbolTable,
        weather: &AprsWeather,
    ) -> Ax25Packet {
        let wind_dir = weather
            .wind_direction()
            .map_or_else(|| "...".to_owned(), |d| format!("{:03}", d.degrees()));
        let wind_spd = weather
            .wind_speed()
            .map_or_else(|| "...".to_owned(), |s| format!("{:03}", s.value()));

        let symbol = AprsSymbol::WEATHER.in_table(symbol_table);
        let mut info = format!("!{}{wind_dir}/{wind_spd}", uncompressed(position, symbol));
        write_weather_tail(&mut info, weather);

        self.into_packet(info.into_bytes())
    }

    /// Make a weather report without a position.
    ///
    /// Wind direction, wind speed, gust and temperature are always in the
    /// packet, as dots when they are not known.
    #[must_use]
    pub fn weather(self, report: &WeatherReport) -> Ax25Packet {
        use std::fmt::Write as _;

        let WeatherReport {
            timestamp,
            weather,
            comment,
        } = report;
        let mut info = format!("_{timestamp}");

        let direction = weather.wind_direction().map_or_else(
            || "...".to_owned(),
            |value| format!("{:03}", value.degrees()),
        );
        let _ = write!(info, "c{direction}");
        let speed = weather
            .wind_speed()
            .map_or_else(|| "...".to_owned(), |value| format!("{:03}", value.value()));
        let _ = write!(info, "s{speed}");
        write_weather_tail(&mut info, weather);
        info.push_str(comment.as_str());

        self.into_packet(info.into_bytes())
    }
}

impl AprsFrameHeader {
    /// Make a compressed position report, without a time.
    ///
    /// It is shorter than [`Self::position_report`], 13 bytes instead of 19 for
    /// the position and symbol, and its position is within a meter. It has no
    /// course, speed or altitude.
    ///
    /// ```
    /// use aprs::{AprsFrameHeader, AprsSymbol, standard_path};
    /// use nmea_codec::Position;
    ///
    /// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
    /// let position = Position::new(49.5, -72.75)?;
    /// let packet = header.position_compressed(position, AprsSymbol::HOUSE, &"Home".parse()?);
    /// assert_eq!(packet.information(), b"!/5L!!<*e7-   Home");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn position_compressed(
        self,
        position: Position,
        symbol: AprsSymbol,
        comment: &CompressedPositionText,
    ) -> Ax25Packet {
        let mut info = vec![b'!'];
        info.extend_from_slice(&compressed(position, symbol));
        // The space in the first place says that the three bytes have no data.
        info.extend_from_slice(b"   ");
        info.extend_from_slice(comment.as_str().as_bytes());
        self.into_packet(info)
    }
}

impl AprsFrameHeader {
    /// Make a status report.
    #[must_use]
    pub fn status(self, text: &StatusText) -> Ax25Packet {
        self.into_packet(format!(">{text}").into_bytes())
    }

    /// Make a status report with a time.
    #[must_use]
    pub fn timestamped_status(
        self,
        timestamp: AprsStatusTimestamp,
        text: &TimestampedStatusText,
    ) -> Ax25Packet {
        self.into_packet(format!(">{timestamp}{text}").into_bytes())
    }
}

impl MiceReport {
    /// Make the packet of this report. Its destination is the latitude and the
    /// message, and names no program.
    #[must_use]
    pub fn to_packet(&self, source: Ax25Address, path: DigipeaterPath) -> Ax25Packet {
        let Self {
            position,
            speed,
            course,
            message,
            symbol,
            status_text,
        } = self;
        let [latitude, longitude] = Angle::pair(*position);

        // The six digits of the latitude have a flag each, P to Y when it is
        // set and 0 to 9 when not: three message bits, north, an offset of the
        // longitude and west (APRS 1.0.1 p.44). The offset is set below 10
        // degrees and from 100 degrees (p.47).
        let [a, b, c] = message.bits();
        let offset = !(10..100).contains(&longitude.degrees);
        let digit = |flag: bool, digit: u8| digit + if flag { b'P' } else { b'0' };
        let destination = [
            digit(a, latitude.degrees / 10),
            digit(b, latitude.degrees % 10),
            digit(c, latitude.minutes / 10),
            digit(!latitude.negative, latitude.minutes % 10),
            digit(offset, latitude.hundredths / 10),
            digit(longitude.negative, latitude.hundredths % 10),
        ];
        let destination = str::from_utf8(&destination)
            .ok()
            .and_then(|digits| Callsign::new(digits).ok())
            .unwrap_or_else(|| unreachable!("letters and digits are a callsign"));

        // What the offset leaves of the longitude (p.47, corrected in 1.1).
        let degrees = match longitude.degrees {
            degrees @ 0..=9 => degrees + 90,
            degrees @ 10..=99 => degrees,
            degrees @ 100..=109 => degrees - 20,
            degrees => degrees - 100,
        };
        let minutes = match longitude.minutes {
            minutes @ 0..=9 => minutes + 60,
            minutes => minutes,
        };

        // The speed and the course share a byte (p.52).
        let (speed, course) = (speed.as_knots(), course.as_degrees());
        let [speed, speed_and_course, course] =
            [speed / 10, speed % 10 * 10 + course / 100, course % 100].map(|value| {
                u8::try_from(value).unwrap_or_else(|_| unreachable!("each is less than 100"))
            });

        let mut info = vec![b'`'];
        info.extend(
            [
                degrees,
                minutes,
                longitude.hundredths,
                speed,
                speed_and_course,
                course,
            ]
            .map(|value| value + 28),
        );
        info.extend([symbol.code(), symbol.table_byte()]);
        info.extend_from_slice(status_text.as_str().as_bytes());

        Ax25Packet::ui(
            Ax25Header {
                source,
                destination: Ax25Address {
                    callsign: destination,
                    ssid: Ssid::ZERO,
                },
                digipeaters: path,
                command_response: CommandResponse::Command,
            },
            info,
        )
    }
}

impl AprsFrameHeader {
    /// Make a telemetry report.
    #[must_use]
    pub fn telemetry(self, report: &TelemetryReport) -> Ax25Packet {
        let TelemetryReport {
            sequence,
            analog: [analog_1, analog_2, analog_3, analog_4, analog_5],
            digital,
            comment,
        } = report;
        let info = format!(
            "T#{sequence},{analog_1},{analog_2},{analog_3},{analog_4},{analog_5},{digital}{comment}",
        );
        self.into_packet(info.into_bytes())
    }

    /// Make the message that names the channels of the telemetry (`PARM.`).
    ///
    /// `addressee` is the station whose telemetry it describes, normally the
    /// sender itself. That holds for the other three messages too.
    #[must_use]
    pub fn telemetry_parm(
        self,
        addressee: &DirectMessageAddressee,
        labels: &TelemetryLabels,
    ) -> Ax25Packet {
        let body = format!("PARM.{labels}");
        self.message_packet_fields(addressee.addressee(), &body, None)
    }

    /// Make the message with the units of the channels (`UNIT.`).
    #[must_use]
    pub fn telemetry_unit(
        self,
        addressee: &DirectMessageAddressee,
        labels: &TelemetryLabels,
    ) -> Ax25Packet {
        let body = format!("UNIT.{labels}");
        self.message_packet_fields(addressee.addressee(), &body, None)
    }

    /// Make the message with the coefficients of the analog channels (`EQNS.`).
    #[must_use]
    pub fn telemetry_eqns(
        self,
        addressee: &DirectMessageAddressee,
        coefficients: &TelemetryEquationCoefficients,
    ) -> Ax25Packet {
        let body = format!("EQNS.{coefficients}");
        self.message_packet_fields(addressee.addressee(), &body, None)
    }

    /// Make the message that says which value of each digital channel means
    /// active, and names the project (`BITS.`).
    #[must_use]
    pub fn telemetry_bits(
        self,
        addressee: &DirectMessageAddressee,
        bit_sense: TelemetryBits,
        project: &TelemetryProjectTitle,
    ) -> Ax25Packet {
        let body = format!("BITS.{bit_sense},{project}");
        self.message_packet_fields(addressee.addressee(), &body, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AprsError;
    use crate::item::{AprsItem, AprsObject, ReportState};
    use crate::message::AprsMessage;
    use crate::mic_e::MiceMessage;
    use crate::packet::{AprsData, AprsReportTimestamp, AprsWeatherTimestamp};
    use crate::position::AprsPosition;
    use crate::reports::{PositionReport, standard_path};
    use crate::telemetry::{
        AprsTelemetry, TelemetryAnalogValue, TelemetryChannel, TelemetryComment, TelemetrySequence,
    };
    use crate::text::{AprsTextError, AprsTextField, ItemName, MiceStatusText, ObjectName};
    use crate::text::{PositionReportText, WeatherComment};
    use crate::units::{Course, Fahrenheit, MiceSpeed, Speed, Tocall};
    use crate::weather::{
        AprsPositionlessWeatherReport, BarometricPressure, Humidity, Luminosity, Snowfall,
        ThreeDigitWeatherValue, WindDirection,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn source() -> TestResult<Ax25Address> {
        Ok(Ax25Address::new("N0CALL", 7)?)
    }

    fn header() -> TestResult<AprsFrameHeader> {
        Ok(AprsFrameHeader::new(
            source()?,
            "APK005".parse()?,
            standard_path(),
        ))
    }

    fn position(
        latitude: f64,
        longitude: f64,
        symbol: AprsSymbol,
        comment: &str,
    ) -> TestResult<PositionReport> {
        Ok(PositionReport {
            position: Position::new(latitude, longitude)?,
            symbol,
            comment: PositionReportText::new(comment)?,
        })
    }

    fn mice(
        latitude: f64,
        longitude: f64,
        knots: u16,
        degrees: u16,
        text: &str,
    ) -> TestResult<MiceReport> {
        Ok(MiceReport::new(
            Position::new(latitude, longitude)?,
            MiceSpeed::new(knots)?,
            Course::new(degrees)?,
            AprsSymbol::CAR,
            MiceStatusText::new(text)?,
        )?)
    }

    fn read_mice(packet: &Ax25Packet) -> Result<AprsPosition, AprsError> {
        AprsPosition::from_mice_bytes(
            packet.header.destination.callsign.as_str(),
            packet.information(),
        )
    }

    /// Fails when the position of `report` is 14 meters or more away from two
    /// coordinates: half a hundredth of a minute in both directions is less.
    fn assert_place(report: &AprsPosition, latitude: f64, longitude: f64) -> TestResult {
        let found = report.position();
        let distance = found.distance_km(Position::new(latitude, longitude)?);
        assert!(
            distance < 0.014,
            "{found} is not {latitude}, {longitude}: {distance} km"
        );
        Ok(())
    }

    fn information(packet: &Ax25Packet) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(packet.information())
    }

    #[test]
    fn every_packet_has_the_addresses_of_its_header() -> TestResult {
        let packet = header()?.status(&StatusText::new("test")?);
        assert_eq!(
            packet.header.to_string(),
            "N0CALL-7>APK005,WIDE1-1,WIDE2-1",
            "addresses of the header"
        );
        assert!(packet.is_ui_without_layer_3(), "{packet}");
        assert_eq!(
            packet.header.command_response,
            CommandResponse::Command,
            "an APRS packet is a command"
        );

        let source = Ax25Address::new("W1AW", 3)?;
        let path: DigipeaterPath = "WIDE2-1".parse()?;
        let selected = AprsFrameHeader::new(source.clone(), Tocall::new("APTEST")?, path.clone());
        assert_eq!(selected.source(), &source, "the header keeps its source");
        assert_eq!(selected.path(), &path, "the header keeps its path");
        assert_eq!(
            selected.tocall().as_str(),
            "APTEST",
            "the header keeps its tocall"
        );
        let packet = selected.status(&StatusText::new("test")?);
        assert_eq!(
            packet.header.to_string(),
            "W1AW-3>APTEST,WIDE2-1",
            "addresses of the second header"
        );
        Ok(())
    }

    #[test]
    fn a_position_report_has_position_symbol_and_text() -> TestResult {
        let packet = header()?.position_report(&position(
            49.058_333,
            -72.029_166,
            AprsSymbol::HOUSE,
            "Test",
        )?);
        assert_eq!(
            information(&packet)?,
            "!4903.50N/07201.75W-Test",
            "report as it is sent"
        );
        let report = AprsPosition::from_bytes(packet.information())?;
        assert_place(&report, 49.058_333, -72.029_166)?;
        assert_eq!(
            report.symbol(),
            AprsSymbol::HOUSE,
            "symbol that was read back"
        );
        assert_eq!(report.comment(), "Test", "comment that was read back");
        Ok(())
    }

    #[test]
    fn a_compressed_position_is_read_back() -> TestResult {
        for (latitude, longitude, text) in [
            (40.5, -60.233, "test"),
            (0.0, 0.0, ""),
            (-33.86, 151.21, "sydney"),
            (90.0, -180.0, ""),
            (-90.0, 180.0, ""),
        ] {
            let packet = header()?.position_compressed(
                Position::new(latitude, longitude)?,
                AprsSymbol::CAR,
                &CompressedPositionText::new(text)?,
            );
            let report = AprsPosition::from_bytes(packet.information())?;
            assert_place(&report, latitude, longitude)?;
            assert_eq!(report.symbol(), AprsSymbol::CAR, "symbol of {packet}");
            assert_eq!(report.comment(), text, "comment of {packet}");
        }
        Ok(())
    }

    #[test]
    fn a_compressed_position_has_room_for_40_bytes_of_text() -> TestResult {
        let text = CompressedPositionText::new(&"c".repeat(CompressedPositionText::MAX_LEN))?;
        let packet =
            header()?.position_compressed(Position::new(0.0, 0.0)?, AprsSymbol::CAR, &text);
        assert_eq!(
            packet.information().len(),
            1 + 13 + 40,
            "data type, compressed position and text"
        );
        assert!(
            packet.information().ends_with(text.as_str().as_bytes()),
            "the text is not cut off"
        );
        assert_eq!(
            CompressedPositionText::new(&"c".repeat(41)),
            Err(AprsTextError::TooLong {
                field: AprsTextField::CompressedPositionText,
                maximum: 40,
                actual: 41,
            }),
            "one byte more does not fit"
        );
        Ok(())
    }

    #[test]
    fn an_object_has_a_padded_name_its_state_and_its_time() -> TestResult {
        for (state, expected) in [
            (
                ReportState::Live,
                ";TORNADO  *151430z4903.50N/07201.75W-Wrn",
            ),
            (
                ReportState::Killed,
                ";TORNADO  _151430z4903.50N/07201.75W-Wrn",
            ),
        ] {
            let sent = ObjectReport {
                name: ObjectName::new("TORNADO")?,
                state,
                timestamp: AprsReportTimestamp::day_hour_minute_utc(15, 14, 30)?,
                report: position(49.058_333, -72.029_166, AprsSymbol::HOUSE, "Wrn")?,
            };
            let packet = header()?.object(&sent);
            assert_eq!(information(&packet)?, expected, "object as it is sent");
            let object = AprsObject::from_bytes(packet.information())?;
            assert_eq!(object.name, sent.name, "name of {expected}");
            assert_eq!(object.state, state, "state of {expected}");
            assert_eq!(object.timestamp, sent.timestamp, "time of {expected}");
            assert_place(&object.report, 49.058_333, -72.029_166)?;
            assert_eq!(
                object.report.symbol(),
                AprsSymbol::HOUSE,
                "symbol of {expected}"
            );
            assert_eq!(object.report.comment(), "Wrn", "comment of {expected}");
        }
        Ok(())
    }

    #[test]
    fn an_object_has_room_for_the_longest_position_text() -> TestResult {
        let text = "x".repeat(PositionReportText::MAX_LEN);
        let packet = header()?.object(&ObjectReport {
            name: ObjectName::new("OBJECT")?,
            state: ReportState::Live,
            timestamp: AprsReportTimestamp::day_hour_minute_utc(15, 14, 30)?,
            report: position(35.0, -97.0, AprsSymbol::CAR, &text)?,
        });
        assert_eq!(
            packet.information().len(),
            37 + PositionReportText::MAX_LEN,
            "name, state, time, position and text"
        );
        assert!(
            packet.information().ends_with(text.as_bytes()),
            "the text is not cut off"
        );
        Ok(())
    }

    #[test]
    fn the_state_of_an_item_ends_its_name() -> TestResult {
        for (state, expected) in [
            (ReportState::Live, ")MARKER!4903.50N/07201.75W-Test item"),
            (ReportState::Killed, ")MARKER_4903.50N/07201.75W-Test item"),
        ] {
            let packet = header()?.item(&ItemReport {
                name: ItemName::new("MARKER")?,
                state,
                report: position(49.058_333, -72.029_166, AprsSymbol::HOUSE, "Test item")?,
            });
            assert_eq!(information(&packet)?, expected, "item as it is sent");
            let item = AprsItem::from_bytes(packet.information())?;
            assert_eq!(item.name.as_str(), "MARKER", "name of {expected}");
            assert_eq!(item.state, state, "state of {expected}");
            assert_place(&item.report, 49.058_333, -72.029_166)?;
            assert_eq!(
                item.report.symbol(),
                AprsSymbol::HOUSE,
                "symbol of {expected}"
            );
            assert_eq!(item.report.comment(), "Test item", "comment of {expected}");
        }
        Ok(())
    }

    #[test]
    fn a_message_has_a_padded_addressee_and_an_optional_id() -> TestResult {
        let id = MessageId::new("42")?;
        for (addressee, text, id, expected) in [
            (
                "N0TEST",
                "Hello 73!",
                Some(&id),
                ":N0TEST   :Hello 73!{42".to_owned(),
            ),
            ("W1AW", "Test msg", None, ":W1AW     :Test msg".to_owned()),
            ("AB", "Hi", None, ":AB       :Hi".to_owned()),
            (
                "N0CALL",
                &"X".repeat(MessageText::MAX_LEN),
                None,
                format!(":N0CALL   :{}", "X".repeat(67)),
            ),
        ] {
            let packet = header()?.message(
                &DirectMessageAddressee::new(addressee)?,
                &MessageText::new(text)?,
                id,
            );
            assert_eq!(information(&packet)?, expected, "message as it is sent");
            let message = AprsMessage::from_bytes(packet.information())?;
            assert_eq!(
                message.addressee().as_str(),
                addressee,
                "addressee of {expected}"
            );
            assert_eq!(message.text(), text, "text of {expected}");
            assert_eq!(message.message_id(), id, "ID of {expected}");
        }
        Ok(())
    }

    #[test]
    fn a_brace_is_text_in_a_bulletin() -> TestResult {
        let packet = header()?.bulletin(
            &BulletinAddressee::new("NWS-WARN")?,
            &BulletinText::new("AR_ASHLEY,{S9JbA")?,
        );
        assert_eq!(
            information(&packet)?,
            ":NWS-WARN :AR_ASHLEY,{S9JbA",
            "the brace begins no ID"
        );
        Ok(())
    }

    fn assert_weather_report(weather: &AprsWeather, comment: &str, expected: &str) -> TestResult {
        let timestamp = AprsWeatherTimestamp::month_day_hour_minute_utc(10, 9, 23, 45)?;
        let packet = header()?.weather(&WeatherReport {
            timestamp,
            weather: weather.clone(),
            comment: WeatherComment::new(comment)?,
        });
        assert_eq!(information(&packet)?, expected, "report as it is sent");
        let received = AprsPositionlessWeatherReport::from_bytes(packet.information())?;
        assert_eq!(received.timestamp(), timestamp, "time of {expected}");
        assert_eq!(received.weather(), weather, "weather of {expected}");
        assert_eq!(received.comment(), comment, "comment of {expected}");
        Ok(())
    }

    #[test]
    fn a_weather_report_has_every_measurement_in_its_order() -> TestResult {
        let mut weather = AprsWeather::new();
        weather.set_wind_direction(Some(WindDirection::new(180)?));
        weather.set_wind_speed(Some(ThreeDigitWeatherValue::new(10)?));
        weather.set_wind_gust(Some(ThreeDigitWeatherValue::new(25)?));
        weather.set_temperature(Some(Fahrenheit::new(72)?));
        weather.set_rain_1h(Some(ThreeDigitWeatherValue::new(5)?));
        weather.set_rain_24h(Some(ThreeDigitWeatherValue::new(50)?));
        weather.set_rain_since_midnight(Some(ThreeDigitWeatherValue::new(100)?));
        weather.set_humidity(Some(Humidity::new(55)?));
        weather.set_pressure(Some(BarometricPressure::new(10_132)?));
        weather.set_luminosity(Some(Luminosity::new(1_234)?));
        weather.set_snowfall(Some(Snowfall::new(0.25)?));
        weather.set_rain_counter(Some(ThreeDigitWeatherValue::new(7)?));
        assert_weather_report(
            &weather,
            "Davis VP2",
            "_10092345c180s010g025t072r005p050P100h55b10132l234s.25#007Davis VP2",
        )
    }

    #[test]
    fn a_weather_report_shows_which_measurements_are_missing() -> TestResult {
        assert_weather_report(&AprsWeather::new(), "", "_10092345c...s...g...t...")?;
        let mut weather = AprsWeather::new();
        weather.set_temperature(Some(Fahrenheit::new(32)?));
        weather.set_pressure(Some(BarometricPressure::new(10_200)?));
        assert_weather_report(&weather, "", "_10092345c...s...g...t032b10200")
    }

    #[test]
    fn a_weather_report_writes_the_largest_measurements_as_they_are() -> TestResult {
        let largest = ThreeDigitWeatherValue::new(999)?;
        let mut weather = AprsWeather::new();
        weather.set_wind_direction(Some(WindDirection::new(360)?));
        weather.set_wind_speed(Some(largest));
        weather.set_wind_gust(Some(largest));
        weather.set_temperature(Some(Fahrenheit::new(-99)?));
        weather.set_rain_1h(Some(largest));
        weather.set_rain_24h(Some(largest));
        weather.set_rain_since_midnight(Some(largest));
        weather.set_humidity(Some(Humidity::new(100)?));
        weather.set_pressure(Some(BarometricPressure::new(99_999)?));
        weather.set_luminosity(Some(Luminosity::new(1_999)?));
        weather.set_snowfall(Some(Snowfall::new(Snowfall::MAX)?));
        weather.set_rain_counter(Some(largest));
        assert_weather_report(
            &weather,
            "",
            "_10092345c360s999g999t-99r999p999P999h00b99999l999s999#999",
        )
    }

    #[test]
    fn a_weather_station_reports_its_position_with_the_weather() -> TestResult {
        let mut weather = AprsWeather::new();
        weather.set_wind_direction(Some(WindDirection::new(90)?));
        weather.set_wind_speed(Some(ThreeDigitWeatherValue::new(10)?));
        weather.set_wind_gust(Some(ThreeDigitWeatherValue::new(15)?));
        weather.set_temperature(Some(Fahrenheit::new(72)?));
        weather.set_rain_since_midnight(Some(ThreeDigitWeatherValue::new(20)?));
        weather.set_humidity(Some(Humidity::new(55)?));
        weather.set_pressure(Some(BarometricPressure::new(10_135)?));
        weather.set_luminosity(Some(Luminosity::new(875)?));
        weather.set_snowfall(Some(Snowfall::new(1.0)?));
        for (latitude, longitude, weather, expected) in [
            (
                35.25,
                -97.75,
                weather,
                "!3515.00N/09745.00W_090/010g015t072P020h55b10135L875s001",
            ),
            (
                0.0,
                0.0,
                AprsWeather::new(),
                "!0000.00N/00000.00E_.../...g...t...",
            ),
        ] {
            let packet = header()?.position_weather(
                Position::new(latitude, longitude)?,
                SymbolTable::Primary,
                &weather,
            );
            assert_eq!(information(&packet)?, expected, "report as it is sent");
            let report = AprsPosition::from_bytes(packet.information())?;
            assert_place(&report, latitude, longitude)?;
            assert_eq!(report.symbol(), AprsSymbol::WEATHER, "symbol of {expected}");
            assert_eq!(report.weather(), Some(&weather), "weather of {expected}");
        }
        Ok(())
    }

    #[test]
    fn a_telemetry_report_has_five_values_and_eight_bits() -> TestResult {
        let analog = [
            TelemetryAnalogValue::new(100)?,
            TelemetryAnalogValue::new(200)?,
            TelemetryAnalogValue::new(300)?,
            TelemetryAnalogValue::new(400)?,
            TelemetryAnalogValue::new(500)?,
        ];
        for (report, expected) in [
            (
                TelemetryReport {
                    sequence: TelemetrySequence::new(42)?,
                    analog,
                    digital: TelemetryBits::new(0b1010_1100),
                    comment: TelemetryComment::new(" pump,OK")?,
                },
                "T#042,100,200,300,400,500,10101100 pump,OK",
            ),
            (
                TelemetryReport {
                    sequence: TelemetrySequence::MIC,
                    analog: [TelemetryAnalogValue::new(999)?; 5],
                    digital: TelemetryBits::new(0xFF),
                    comment: TelemetryComment::default(),
                },
                "T#MIC,999,999,999,999,999,11111111",
            ),
        ] {
            let packet = header()?.telemetry(&report);
            assert_eq!(information(&packet)?, expected, "report as it is sent");
            let received = AprsTelemetry::from_bytes(packet.information())?;
            assert_eq!(
                received.sequence(),
                report.sequence.as_number().map(u32::from),
                "{expected}"
            );
            assert_eq!(
                received.analog(),
                report.analog.map(|reading| Some(reading.value().into())),
                "{expected}"
            );
            let digital = TelemetryChannel::ALL.last_chunk().ok_or("eight channels")?;
            assert_eq!(
                received.digital(),
                digital.map(|channel| report.digital.channel(channel)),
                "{expected}"
            );
            assert_eq!(received.comment(), report.comment.as_str(), "{expected}");
        }
        Ok(())
    }

    #[test]
    fn a_telemetry_definition_has_the_given_fields_and_no_more() -> TestResult {
        let own = DirectMessageAddressee::new("N0CALL-7")?;
        let all = TelemetryLabels::new(&[
            "Vbatt", "Temp", "RSSI", "", "", "Door", "PIR", "", "", "", "", "", "",
        ])?;
        let two = TelemetryLabels::new(&["Battery", "Btemp"])?;
        let units = TelemetryLabels::new(&[
            "v/100", "deg.F", "deg.F", "Mbar", "Kft", "Click", "OPEN", "on", "on", "hi",
        ])?;
        let fifteen = TelemetryEquationCoefficients::new(&[
            0.0, 0.1, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ])?;
        let three = TelemetryEquationCoefficients::new(&[0.0, 0.1, 0.0])?;
        for (packet, expected) in [
            (
                header()?.telemetry_parm(&own, &all),
                "PARM.Vbatt,Temp,RSSI,,,Door,PIR,,,,,,",
            ),
            (header()?.telemetry_parm(&own, &two), "PARM.Battery,Btemp"),
            (
                header()?.telemetry_unit(&own, &units),
                "UNIT.v/100,deg.F,deg.F,Mbar,Kft,Click,OPEN,on,on,hi",
            ),
            (
                header()?.telemetry_eqns(&own, &fifteen),
                "EQNS.0,0.1,0,0,0.5,0,0,0,0,0,0,0,0,0,0",
            ),
            (header()?.telemetry_eqns(&own, &three), "EQNS.0,0.1,0"),
            (
                header()?.telemetry_bits(
                    &own,
                    TelemetryBits::new(0b1010_1100),
                    &TelemetryProjectTitle::new("Weather station")?,
                ),
                "BITS.10101100,Weather station",
            ),
        ] {
            assert_eq!(
                information(&packet)?,
                format!(":N0CALL-7 :{expected}"),
                "definition as it is sent"
            );
            let message = AprsMessage::from_bytes(packet.information())?;
            assert_eq!(message.text(), expected, "{expected} is read back");
        }
        Ok(())
    }

    #[test]
    fn a_status_report_ends_with_its_text() -> TestResult {
        for (text, expected) in [("On the air in FM18", ">On the air in FM18"), ("", ">")] {
            let packet = header()?.status(&StatusText::new(text)?);
            assert_eq!(information(&packet)?, expected, "report as it is sent");
            let AprsData::Status(status) = AprsData::from_bytes(packet.information())? else {
                return Err(format!("{packet} is no status report").into());
            };
            assert_eq!(status.text(), text, "text that was read back");
        }
        Ok(())
    }

    #[test]
    fn a_status_report_has_its_time_in_front_of_the_text() -> TestResult {
        let timestamp = AprsStatusTimestamp::day_hour_minute_utc(9, 23, 45)?;
        let packet =
            header()?.timestamped_status(timestamp, &TimestampedStatusText::new("On the air")?);
        assert_eq!(
            information(&packet)?,
            ">092345zOn the air",
            "report as it is sent"
        );
        let AprsData::Status(status) = AprsData::from_bytes(packet.information())? else {
            return Err(format!("{packet} is no status report").into());
        };
        assert_eq!(
            status.timestamp(),
            Some(timestamp),
            "time that was read back"
        );
        assert_eq!(status.text(), "On the air", "text that was read back");

        let longest = TimestampedStatusText::new(&"s".repeat(TimestampedStatusText::MAX_LEN))?;
        let packet = header()?.timestamped_status(timestamp, &longest);
        assert_eq!(
            packet.information().len(),
            1 + 7 + 55,
            "data type, time and longest text"
        );
        Ok(())
    }

    #[test]
    fn a_mice_report_is_read_back() -> TestResult {
        for (latitude, longitude, knots, degrees) in [
            (35.258, -97.755, 121, 212),
            (51.5, -0.1, 0, 0),
            (-33.86, 151.21, 50, 180),
            (35.0, -97.0, 55, 270),
            (40.0, -74.0, 0, 0),
            (35.0, 140.0, 10, 90),
            (35.0, -105.5, 799, 360),
        ] {
            let packet = mice(latitude, longitude, knots, degrees, "test")?
                .to_packet(source()?, standard_path());
            let report = read_mice(&packet)?;
            assert_place(&report, latitude, longitude)?;
            assert_eq!(
                report.speed().map(Speed::as_knots),
                Some(f64::from(knots)),
                "{packet}"
            );
            // Mic-E has no course 0: it says that the course is unknown.
            assert_eq!(
                report.course().map(Course::as_degrees),
                (degrees != 0).then_some(degrees),
                "{packet}"
            );
            assert_eq!(report.symbol(), AprsSymbol::CAR, "{packet}");
            assert_eq!(report.comment(), "test", "{packet}");
        }
        Ok(())
    }

    #[test]
    fn a_mice_report_has_its_message_in_the_destination() -> TestResult {
        for message in [
            MiceMessage::OffDuty,
            MiceMessage::EnRoute,
            MiceMessage::InService,
            MiceMessage::Returning,
            MiceMessage::Committed,
            MiceMessage::Special,
            MiceMessage::Priority,
            MiceMessage::Emergency,
        ] {
            let packet = mice(35.25, -97.75, 10, 90, "")?
                .with_message(message)
                .to_packet(source()?, standard_path());
            assert_eq!(
                read_mice(&packet)?.mice_message(),
                Some(message),
                "{packet}"
            );
        }
        Ok(())
    }

    /// The degrees below 10 use the high column 118 to 127 of the table and set
    /// the longitude offset in the fifth character of the destination (APRS
    /// 1.0.1 §10 p.47).
    #[test]
    fn a_mice_longitude_below_ten_degrees_sets_the_offset() -> TestResult {
        let packet = mice(51.5, -0.1, 0, 0, "")?.to_packet(source()?, standard_path());
        assert_eq!(packet.information().get(1), Some(&118), "{packet}");
        let offset = packet
            .header
            .destination
            .callsign
            .as_str()
            .as_bytes()
            .get(4);
        assert!(
            offset.is_some_and(|character| (b'P'..=b'Y').contains(character)),
            "{packet}"
        );
        Ok(())
    }

    #[test]
    fn mice_hundredths_of_a_minute_carry_into_the_degrees() -> TestResult {
        let packet = mice(35.0, -97.999_983_3, 0, 0, "")?.to_packet(source()?, standard_path());
        assert_eq!(packet.information().get(3), Some(&28), "{packet}");
        assert_place(&read_mice(&packet)?, 35.0, -97.999_983_3)?;
        Ok(())
    }

    /// The codes of the degrees and of the minutes are not in the order of
    /// their values (APRS 1.0.1 §10 pp.47-48).
    #[test]
    fn every_minute_of_longitude_is_read_back_from_a_mice_report() -> TestResult {
        for minutes in 0..180 * 60 {
            let longitude = f64::from(minutes) / 60.0;
            for longitude in [longitude, -longitude] {
                let packet = mice(35.0, longitude, 0, 0, "")?.to_packet(source()?, standard_path());
                assert_place(&read_mice(&packet)?, 35.0, longitude)?;
            }
        }
        Ok(())
    }

    #[test]
    fn mice_longitudes_end_below_180_degrees() -> TestResult {
        for longitude in [180.0, -180.0, 179.999_99, -179.999_99] {
            let report = MiceReport::new(
                Position::new(0.0, longitude)?,
                MiceSpeed::new(0)?,
                Course::new(0)?,
                AprsSymbol::CAR,
                MiceStatusText::new("")?,
            );
            assert_eq!(
                report,
                Err(AprsError::UnrepresentableMiceLongitude),
                "{longitude}"
            );
        }
        for longitude in [179.999_8, -179.999_8] {
            let packet = mice(0.0, longitude, 0, 0, "")?.to_packet(source()?, standard_path());
            assert_eq!(
                packet.information().get(1..4),
                Some([107, 87, 127].as_slice()),
                "{longitude}"
            );
            assert_place(&read_mice(&packet)?, 0.0, longitude)?;
        }
        Ok(())
    }

    #[test]
    fn the_longest_mice_text_fills_the_information_field() -> TestResult {
        let text = "m".repeat(MiceStatusText::MAX_LEN);
        let packet = mice(35.258, -97.755, 121, 212, &text)?.to_packet(source()?, standard_path());
        assert_eq!(packet.information().len(), 256, "the text fills the field");
        assert!(
            packet.information().ends_with(text.as_bytes()),
            "the text is not cut off"
        );
        assert_eq!(
            MiceStatusText::new(&"m".repeat(MiceStatusText::MAX_LEN + 1)),
            Err(AprsTextError::TooLong {
                field: AprsTextField::MiceStatusText,
                maximum: 247,
                actual: 248,
            }),
            "one byte more does not fit"
        );
        Ok(())
    }
}
