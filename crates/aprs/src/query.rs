//! Questions to other stations (APRS 1.2, chapter 15).

use std::fmt;

use ax25_codec::Ax25Address;
use checked_newtype::forward_formats;
use nmea_codec::Position;

use crate::AprsWireTextField;
use crate::error::AprsError;
use crate::text::{decode_wire_ascii, without_line_end};
use crate::units::Speed;

/// A question to other stations, a text that begins with `?` (APRS 1.2, chapter
/// 15).
///
/// The first three variants are general queries. Each is the information of a
/// packet and goes to all stations, or to all in an [area](QueryArea). The
/// others go to one station, as the text of a message
/// ([`AprsMessage::query`](crate::AprsMessage::query)). A station ignores a
/// query that it does not know.
///
/// ```
/// use aprs::AprsQuery;
/// use nmea_codec::Position;
///
/// let here = Position::new(35.25, -117.5)?;
/// let query = AprsQuery::from_bytes(b"?APRS? 34.02,-117.15,0200")?;
/// let is_for_this_station = query.area().is_none_or(|area| area.contains(here));
/// if matches!(query, AprsQuery::Stations(_)) && is_for_this_station {
///     // Send the position and the status of this station.
/// }
/// # assert!(is_for_this_station);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AprsQuery {
    /// `?APRS?` to all stations: their position and status.
    Stations(Option<QueryArea>),
    /// `?IGATE?` to all gateways to the Internet: their
    /// [capabilities](crate::AprsData::StationCapabilities).
    Gateways(Option<QueryArea>),
    /// `?WX?` to all weather stations: their weather, and their position if the
    /// weather report has none.
    WeatherStations(Option<QueryArea>),
    /// `?APRSD`: the stations that the asked one has heard without a
    /// digipeater.
    HeardDirect,
    /// `?APRSH` and a callsign: whether and how often the asked station has
    /// heard this one.
    Heard(Ax25Address),
    /// `?APRSM`: the messages that wait for the asking station.
    Messages,
    /// `?APRSO`: the objects of the asked station.
    Objects,
    /// `?APRSP`: the position of the asked station.
    #[doc(alias = "Position Request")]
    Position,
    /// `?APRSS`: the status of the asked station.
    Status,
    /// `?APRST`: the path on which the query came to the asked station.
    Route,
    /// `?PING?`: the same as [`Self::Route`].
    Ping,
    /// Any other query.
    Other(QueryText),
}

impl AprsQuery {
    /// Read a query, from its `?`. Spaces behind it are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without a `?` or for a control
    /// character, and [`AprsError::InvalidTextByte`] for a byte that is not
    /// ASCII.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        let body = without_line_end(info)
            .strip_prefix(b"?")
            .ok_or(AprsError::InvalidFormat)?;
        let text = decode_wire_ascii(AprsWireTextField::QueryBody, body)?.trim_end_matches(' ');
        if text.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(AprsError::InvalidFormat);
        }
        Ok(Self::read_defined(text).unwrap_or_else(|| Self::Other(QueryText(text.to_owned()))))
    }

    /// Read a query that APRS defines, without its `?`.
    fn read_defined(text: &str) -> Option<Self> {
        Some(match text {
            "APRSD" => Self::HeardDirect,
            "APRSM" => Self::Messages,
            "APRSO" => Self::Objects,
            "APRSP" => Self::Position,
            "APRSS" => Self::Status,
            "APRST" => Self::Route,
            "PING?" => Self::Ping,
            _ => {
                if let Some(station) = text.strip_prefix("APRSH") {
                    return station.parse().ok().map(Self::Heard);
                }
                let (stations, area) = text.split_once('?')?;
                let area = match area {
                    "" => None,
                    _ => Some(QueryArea::read(area)?),
                };
                match stations {
                    "APRS" => Self::Stations(area),
                    "IGATE" => Self::Gateways(area),
                    "WX" => Self::WeatherStations(area),
                    _ => return None,
                }
            }
        })
    }

    /// Return the area of a general query, or `None` if it goes to all stations
    /// or is a query to one station.
    #[must_use]
    pub const fn area(&self) -> Option<&QueryArea> {
        match self {
            Self::Stations(area) | Self::Gateways(area) | Self::WeatherStations(area) => {
                area.as_ref()
            }
            _ => None,
        }
    }
}

/// Writes the query as a station sends it, for example `?APRSP`.
/// [`AprsQuery::from_bytes`] reads the same query from this text.
impl fmt::Display for AprsQuery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Stations(_) => "APRS?",
            Self::Gateways(_) => "IGATE?",
            Self::WeatherStations(_) => "WX?",
            Self::HeardDirect => "APRSD",
            Self::Heard(station) => return write!(formatter, "?APRSH{station}"),
            Self::Messages => "APRSM",
            Self::Objects => "APRSO",
            Self::Position => "APRSP",
            Self::Status => "APRSS",
            Self::Route => "APRST",
            Self::Ping => "PING?",
            Self::Other(text) => text.as_str(),
        };
        let area = self.area().map_or("", |area| &area.text);
        write!(formatter, "?{text}{area}")
    }
}

/// The circle in which stations answer a general [query](AprsQuery): 200 miles
/// around 34.02 degrees north and 117.15 degrees west in
/// `?APRS? 34.02,-117.15,0200`.
///
/// It keeps the text that it was read from, so that a query is written as it
/// was received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryArea {
    text: String,
    center: Position,
    radius_miles: u16,
}

impl QueryArea {
    /// The longest radius, as it has four digits.
    pub const MAX_RADIUS_MILES: u16 = 9_999;

    /// Make an area. Its center is rounded to four decimals of a degree, which
    /// moves it by less than ten meters.
    ///
    /// ```
    /// use aprs::{AprsQuery, QueryArea};
    /// use nmea_codec::Position;
    ///
    /// let area = QueryArea::new(Position::new(34.02, -117.15)?, 200)?;
    /// let query = AprsQuery::WeatherStations(Some(area));
    /// assert_eq!(query.to_string(), "?WX? 34.0200,-117.1500,0200");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] above [`Self::MAX_RADIUS_MILES`].
    pub fn new(center: Position, radius_miles: u16) -> Result<Self, AprsError> {
        let (latitude, longitude) = (center.latitude.degrees(), center.longitude.degrees());
        // A positive number begins with a space instead of a sign.
        let text = format!("{latitude:+.4},{longitude:+.4},{radius_miles:04}").replace('+', " ");
        Self::read(&text).ok_or(AprsError::InvalidFormat)
    }

    /// Read the latitude, longitude and radius behind the `?` of a query.
    fn read(text: &str) -> Option<Self> {
        let fields: Vec<_> = text.split(',').map(str::trim).collect();
        let [latitude, longitude, radius] = fields.as_slice() else {
            return None;
        };
        let radius_miles = radius.parse().ok()?;
        (radius_miles <= Self::MAX_RADIUS_MILES).then_some(Self {
            text: text.to_owned(),
            center: Position::new(latitude.parse().ok()?, longitude.parse().ok()?).ok()?,
            radius_miles,
        })
    }

    /// Return the center.
    #[must_use]
    pub const fn center(&self) -> Position {
        self.center
    }

    /// Return the radius in statute miles.
    #[must_use]
    pub const fn radius_miles(&self) -> u16 {
        self.radius_miles
    }

    /// Return whether `place` is in the area.
    #[must_use]
    pub fn contains(&self, place: Position) -> bool {
        const KILOMETERS_PER_MILE: f64 = Speed::MPH_TO_KMH;
        self.center.distance_km(place) <= f64::from(self.radius_miles) * KILOMETERS_PER_MILE
    }
}

/// The text of a query that APRS does not define, without its `?`: printable
/// ASCII. [`AprsQuery::from_bytes`] makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryText(String);

impl QueryText {
    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

forward_formats!(QueryText, as_str: Display);

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_query_asks_for_what_aprs_defines() -> TestResult {
        let area = || QueryArea::read(" 34.02,-117.15,0200");
        for (text, query) in [
            ("?APRS?", AprsQuery::Stations(None)),
            ("?APRS? 34.02,-117.15,0200", AprsQuery::Stations(area())),
            ("?IGATE?", AprsQuery::Gateways(None)),
            ("?IGATE? 34.02,-117.15,0200", AprsQuery::Gateways(area())),
            ("?WX?", AprsQuery::WeatherStations(None)),
            (
                "?WX? 34.02,-117.15,0200",
                AprsQuery::WeatherStations(area()),
            ),
            ("?APRSD", AprsQuery::HeardDirect),
            ("?APRSHN0CALL", AprsQuery::Heard("N0CALL".parse()?)),
            ("?APRSHN0CALL-11", AprsQuery::Heard("N0CALL-11".parse()?)),
            ("?APRSM", AprsQuery::Messages),
            ("?APRSO", AprsQuery::Objects),
            ("?APRSP", AprsQuery::Position),
            ("?APRSS", AprsQuery::Status),
            ("?APRST", AprsQuery::Route),
            ("?PING?", AprsQuery::Ping),
        ] {
            assert_eq!(AprsQuery::from_bytes(text.as_bytes())?, query, "{text}");
            assert_eq!(query.to_string(), text, "{query:?}");
        }
        Ok(())
    }

    #[test]
    fn any_other_query_keeps_its_text() -> TestResult {
        for text in [
            "",
            "FOOBAR",
            "aprsp",
            "APRS",
            "WX",
            "IGATE",
            "PING",
            "APRST?",
            "APRSPN0CALL",
            // No station, and names that are not written so.
            "APRSH",
            "APRSH N0CALL",
            "APRSHn0call",
            "APRSHN0CALL-07",
            "APRSHN0CALL-WX",
            // Places that are not on the earth, and other numbers of fields.
            "APRS? 34.02,-117.15",
            "APRS? 34.02,-117.15,0200,1",
            "APRS? 34.02,,0200",
            "APRS? 90.01,-117.15,0200",
            "APRS? 34.02,-180.01,0200",
            "APRS? nan,-117.15,0200",
            "APRS? 34.02,-117.15,10000",
            "APRS? 34.02,-117.15,-200",
            "FOOBAR? 34.02,-117.15,0200",
        ] {
            let query = AprsQuery::from_bytes(format!("?{text}").as_bytes())?;
            assert_eq!(
                query,
                AprsQuery::Other(QueryText(text.to_owned())),
                "{text}"
            );
            assert_eq!(query.to_string(), format!("?{text}"), "{query:?}");
            assert_eq!(query.area(), None, "{text}");
        }
        Ok(())
    }

    #[test]
    fn spaces_and_a_line_end_behind_a_query_are_ignored() -> TestResult {
        for (text, query) in [
            ("?APRSHN0CALL   ", AprsQuery::Heard("N0CALL".parse()?)),
            ("?APRS? \r\n", AprsQuery::Stations(None)),
            ("?APRSP\r", AprsQuery::Position),
            ("?A B \n", AprsQuery::Other(QueryText("A B".to_owned()))),
        ] {
            assert_eq!(
                AprsQuery::from_bytes(text.as_bytes())?,
                query,
                "{}",
                text.escape_debug()
            );
        }
        Ok(())
    }

    #[test]
    fn a_query_is_printable_ascii_behind_a_question_mark() {
        for info in [b"".as_slice(), b"APRSP", b"?PING\t?", b"?\0"] {
            assert_eq!(
                AprsQuery::from_bytes(info),
                Err(AprsError::InvalidFormat),
                "{}",
                info.escape_ascii()
            );
        }
        assert_eq!(
            AprsQuery::from_bytes(b"?PING\xFF"),
            Err(AprsError::InvalidTextByte {
                field: AprsWireTextField::QueryBody,
                index: 4,
                byte: 0xFF,
            }),
            "the error names the byte"
        );
    }

    #[test]
    fn an_area_is_read_as_other_programs_write_it() -> TestResult {
        for (text, center, radius_miles) in [
            (" 34.02,-117.15,0200", (34.02, -117.15), 200),
            ("-34.0,18.50,50", (-34.0, 18.5), 50),
            ("34,117, 9999", (34.0, 117.0), 9_999),
            (" 0, 0,0", (0.0, 0.0), 0),
        ] {
            let info = format!("?APRS?{text}");
            let query = AprsQuery::from_bytes(info.as_bytes())?;
            let area = query.area().ok_or("no area")?;
            assert_eq!(area.center(), Position::new(center.0, center.1)?, "{text}");
            assert_eq!(area.radius_miles(), radius_miles, "{text}");
            assert_eq!(query.to_string(), info, "the text stays");
        }
        Ok(())
    }

    #[test]
    fn an_area_is_written_with_a_space_or_a_minus_sign() -> TestResult {
        for (center, radius_miles, text) in [
            ((34.02, -117.15), 200, "?APRS? 34.0200,-117.1500,0200"),
            ((-34.123_46, 18.5), 7, "?APRS?-34.1235, 18.5000,0007"),
            ((90.0, -180.0), 9_999, "?APRS? 90.0000,-180.0000,9999"),
        ] {
            let area = QueryArea::new(Position::new(center.0, center.1)?, radius_miles)?;
            assert_eq!(AprsQuery::Stations(Some(area)).to_string(), text, "{text}");
        }
        assert_eq!(
            QueryArea::new(Position::new(0.0, 0.0)?, 10_000),
            Err(AprsError::InvalidFormat),
            "the radius has four digits"
        );
        Ok(())
    }

    #[test]
    fn an_area_contains_the_places_within_its_radius() -> TestResult {
        // 200 miles are 2.894 degrees of latitude.
        let area = QueryArea::new(Position::new(34.0, -117.0)?, 200)?;
        for (latitude, longitude, expected) in [
            (34.0, -117.0, true),
            (36.89, -117.0, true),
            (36.90, -117.0, false),
            (31.11, -117.0, true),
            (31.10, -117.0, false),
            (34.0, -113.6, true),
            (34.0, -113.4, false),
        ] {
            assert_eq!(
                area.contains(Position::new(latitude, longitude)?),
                expected,
                "{latitude}, {longitude}"
            );
        }
        Ok(())
    }
}
