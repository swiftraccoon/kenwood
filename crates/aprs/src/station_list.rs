//! The stations that were heard, and what they last reported.

use std::cmp::Reverse;
use std::collections::{HashMap, hash_map};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use ax25_codec::{Ax25Address, DigipeaterPath};
use checked_newtype::{checked_value_traits, finite_float_traits, forward_formats};
use nmea_codec::Position;

use crate::packet::AprsData;
use crate::position::AprsPosition;
use crate::weather::{AprsPositionlessWeatherReport, AprsWeather};

/// What is wrong with a [`StationRadius`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StationRadiusError {
    /// It is infinite or no number.
    NonFinite {
        /// The value.
        kilometers: f64,
    },
    /// It is negative.
    Negative {
        /// The value.
        kilometers: f64,
    },
}

impl std::fmt::Display for StationRadiusError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFinite { kilometers } => write!(
                formatter,
                "station radius must be finite; received {kilometers} kilometers"
            ),
            Self::Negative { kilometers } => write!(
                formatter,
                "station radius must be nonnegative; received {kilometers} kilometers"
            ),
        }
    }
}
impl std::error::Error for StationRadiusError {}

/// A distance in kilometers for [`StationList::nearby`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StationRadius(f64);
impl StationRadius {
    /// Make a radius of kilometers.
    ///
    /// # Errors
    ///
    /// Returns [`StationRadiusError`] for a number that is negative or infinite,
    /// and for NaN.
    pub fn new(kilometers: f64) -> Result<Self, StationRadiusError> {
        if !kilometers.is_finite() {
            return Err(StationRadiusError::NonFinite { kilometers });
        }
        if kilometers < 0.0 {
            return Err(StationRadiusError::Negative { kilometers });
        }
        Ok(Self(kilometers))
    }
    /// Return the radius in kilometers.
    #[must_use]
    pub const fn kilometers(self) -> f64 {
        self.0
    }
}

checked_value_traits!(StationRadius, f64, kilometers, StationRadiusError);
finite_float_traits!(StationRadius, kilometers);
forward_formats!(StationRadius, kilometers: Display, LowerExp, UpperExp);

/// The stations that were heard, up to a number of them and an age. Each SSID
/// of a callsign is a station of its own.
///
/// ```
/// use aprs::{AprsData, StationList};
/// use ax25_codec::DigipeaterPath;
/// use std::num::NonZeroUsize;
/// use std::time::{Duration, Instant};
///
/// let capacity = NonZeroUsize::new(500).ok_or("zero")?;
/// let mut stations = StationList::new(capacity, Duration::from_hours(1));
/// let data = AprsData::from_bytes(b">Monitoring")?;
/// let _station =
///     stations.update(&"W1AW-3".parse()?, &data, &DigipeaterPath::empty(), Instant::now());
///
/// for station in stations.recent() {
///     println!("{} {}", station.address(), station.last_status().unwrap_or_default());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct StationList {
    stations: HashMap<Ax25Address, StationEntry>,
    max_entries: NonZeroUsize,
    max_age: Duration,
}

/// What a station last reported, and when and how often it was heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationEntry {
    address: Ax25Address,
    last_heard: Instant,
    last_position_report: Option<AprsPosition>,
    last_status: Option<String>,
    last_weather: Option<AprsWeather>,
    /// Few stations send one, and it is large.
    last_positionless_weather: Option<Box<AprsPositionlessWeatherReport>>,
    packet_count: u32,
    last_path: DigipeaterPath,
}

impl StationEntry {
    /// Return the address of the station.
    #[must_use]
    pub const fn address(&self) -> &Ax25Address {
        &self.address
    }
    /// Return when the station was last heard.
    #[must_use]
    pub const fn last_heard(&self) -> Instant {
        self.last_heard
    }
    /// Return the last position of the station.
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.last_position_report
            .as_ref()
            .map(AprsPosition::position)
    }
    /// Return the last position report of the station about itself, not one of an
    /// object or item.
    #[must_use]
    pub const fn last_position_report(&self) -> Option<&AprsPosition> {
        self.last_position_report.as_ref()
    }
    /// Return the text of the last status.
    #[must_use]
    pub fn last_status(&self) -> Option<&str> {
        self.last_status.as_deref()
    }
    /// Return the last weather, from a report with or without a position.
    #[must_use]
    pub const fn last_weather(&self) -> Option<&AprsWeather> {
        self.last_weather.as_ref()
    }
    /// Return the last weather report without a position.
    #[must_use]
    pub fn last_positionless_weather(&self) -> Option<&AprsPositionlessWeatherReport> {
        self.last_positionless_weather.as_deref()
    }
    /// Return how many packets of the station were heard. The count stops at
    /// `u32::MAX`.
    #[must_use]
    pub const fn packet_count(&self) -> u32 {
        self.packet_count
    }
    /// Return the path of the last packet.
    #[must_use]
    pub const fn last_path(&self) -> &DigipeaterPath {
        &self.last_path
    }
    /// Return how long ago the station was last heard, or zero if `now` is
    /// before that.
    #[must_use]
    pub fn age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_heard)
    }
}

/// The stations of a [`StationList`] in no particular order.
#[derive(Debug, Clone)]
pub struct StationIter<'a>(hash_map::Values<'a, Ax25Address, StationEntry>);
impl<'a> Iterator for StationIter<'a> {
    type Item = &'a StationEntry;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}
impl ExactSizeIterator for StationIter<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
}
impl std::iter::FusedIterator for StationIter<'_> {}
impl<'a> IntoIterator for &'a StationList {
    type Item = &'a StationEntry;
    type IntoIter = StationIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl StationList {
    /// Make an empty list for at most `max_entries` stations.
    ///
    /// [`Self::purge_expired`] removes those that were not heard for `max_age`.
    #[must_use]
    pub fn new(max_entries: NonZeroUsize, max_age: Duration) -> Self {
        Self {
            stations: HashMap::new(),
            max_entries,
            max_age,
        }
    }
    /// Record a packet that was heard at `now`, and return its station.
    ///
    /// Positions, status texts and weather are kept. Any other packet only says
    /// that the station was heard. A new station in a full list takes the place
    /// of the one that was heard longest ago.
    pub fn update(
        &mut self,
        source: &Ax25Address,
        data: &AprsData,
        path: &DigipeaterPath,
        now: Instant,
    ) -> &StationEntry {
        if self.stations.len() >= self.max_entries.get() && !self.stations.contains_key(source) {
            self.evict_oldest();
        }
        let entry = self
            .stations
            .entry(source.clone())
            .or_insert_with(|| StationEntry {
                address: source.clone(),
                last_heard: now,
                last_position_report: None,
                last_status: None,
                last_weather: None,
                last_positionless_weather: None,
                packet_count: 0,
                last_path: DigipeaterPath::empty(),
            });
        entry.last_heard = entry.last_heard.max(now);
        entry.packet_count = entry.packet_count.saturating_add(1);
        if &entry.last_path != path {
            entry.last_path.clone_from(path);
        }
        match data {
            AprsData::Position(report) => {
                if let Some(weather) = report.weather() {
                    entry.last_weather = Some(weather.clone());
                }
                entry.last_position_report = Some(report.clone());
            }
            AprsData::Status(status) => entry.last_status = Some(status.text().to_owned()),
            AprsData::PositionlessWeather(report) => {
                entry.last_weather = Some(report.weather().clone());
                entry.last_positionless_weather = Some(Box::new(report.clone()));
            }
            // Every other packet says of its station only that it was heard.
            _ => {}
        }
        entry
    }
    /// Return the station with this address.
    #[must_use]
    pub fn get(&self, address: &Ax25Address) -> Option<&StationEntry> {
        self.stations.get(address)
    }
    /// Return the stations in no particular order.
    #[must_use]
    pub fn iter(&self) -> StationIter<'_> {
        StationIter(self.stations.values())
    }
    /// Return the stations, the one that was heard last first.
    #[must_use]
    pub fn recent(&self) -> Vec<&StationEntry> {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_by_key(|entry| Reverse(entry.last_heard));
        entries
    }
    /// Return the stations at most `radius` away from `position`, in no
    /// particular order. A station that has not sent its position is not among
    /// them.
    pub fn nearby(
        &self,
        position: Position,
        radius: StationRadius,
    ) -> impl Iterator<Item = &StationEntry> {
        self.iter().filter(move |entry| {
            entry
                .position()
                .is_some_and(|there| position.distance_km(there) <= radius.kilometers())
        })
    }
    /// Return when [`Self::purge_expired`] has a station to remove, if no packet
    /// comes before, or `None` for an empty list.
    #[must_use]
    pub fn next_expiry(&self) -> Option<Instant> {
        self.iter()
            .filter_map(|entry| entry.last_heard.checked_add(self.max_age))
            .min()
    }
    /// Remove the stations that were not heard for the time in [`Self::new`].
    pub fn purge_expired(&mut self, now: Instant) {
        let max_age = self.max_age;
        self.stations.retain(|_, entry| {
            now.checked_duration_since(entry.last_heard)
                .is_none_or(|age| age < max_age)
        });
    }
    /// Return the number of stations.
    #[must_use]
    pub fn len(&self) -> usize {
        self.stations.len()
    }
    /// Return whether there are no stations.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }
    fn evict_oldest(&mut self) {
        if let Some(address) = self
            .stations
            .iter()
            .min_by_key(|(_, entry)| entry.last_heard)
            .map(|(key, _)| key.clone())
        {
            let _removed = self.stations.remove(&address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::AprsSymbol;
    type TestResult = Result<(), Box<dyn std::error::Error>>;
    fn list(capacity: usize, age: Duration) -> Result<StationList, Box<dyn std::error::Error>> {
        Ok(StationList::new(
            NonZeroUsize::new(capacity).ok_or("positive fixture capacity")?,
            age,
        ))
    }
    fn position(latitude: f64, longitude: f64) -> Result<AprsData, nmea_codec::CoordinateError> {
        Ok(AprsData::Position(AprsPosition::new(
            Position::new(latitude, longitude)?,
            AprsSymbol::CAR,
        )))
    }
    /// Record a packet that came without a digipeater.
    fn hear(stations: &mut StationList, source: &Ax25Address, data: &AprsData, now: Instant) {
        let _entry = stations.update(source, data, &DigipeaterPath::empty(), now);
    }
    #[test]
    fn a_station_is_known_by_its_whole_address_and_has_its_last_path() -> TestResult {
        let mut stations = list(100, Duration::from_secs(60))?;
        assert!(stations.is_empty());
        let first = Ax25Address::new("N0CALL", 1)?;
        let second = Ax25Address::new("N0CALL", 2)?;
        let now = Instant::now();
        let data = position(35.0, -97.0)?;
        let path = DigipeaterPath::new(vec![ax25_codec::RouteEntry::new("WIDE1", 1)?])?;
        hear(&mut stations, &first, &data, now);
        hear(&mut stations, &second, &data, now);
        let entry = stations.update(&first, &data, &path, now);
        assert_eq!(entry.address(), &first);
        assert_eq!(entry.packet_count(), 2);
        assert_eq!(entry.last_path(), &path);
        assert_eq!(
            entry.position(),
            Some(Position::new(35.0, -97.0)?),
            "position of the last report"
        );
        assert_eq!(
            entry.age(now + Duration::from_secs(10)),
            Duration::from_secs(10)
        );
        hear(&mut stations, &first, &data, now);
        let entry = stations.get(&first).ok_or("first SSID")?;
        assert_eq!(
            entry.last_path(),
            &DigipeaterPath::empty(),
            "path of the last packet"
        );
        assert_eq!(stations.iter().len(), 2);
        assert_eq!((&stations).into_iter().count(), 2);
        assert_eq!(
            stations
                .iter()
                .map(StationEntry::address)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            2
        );
        Ok(())
    }
    #[test]
    fn status_weather_and_messages_update_only_their_station_fields() -> TestResult {
        let mut stations = list(10, Duration::from_secs(60))?;
        let source = Ax25Address::new("W1AW", 0)?;
        let now = Instant::now();
        hear(&mut stations, &source, &position(35.0, -97.0)?, now);
        for information in [
            b">Sunny".as_slice(),
            b"_10092345c180s010g...t072h55",
            b":W1AW     :Hello",
        ] {
            hear(
                &mut stations,
                &source,
                &AprsData::from_bytes(information)?,
                now,
            );
        }
        let entry = stations.get(&source).ok_or("station")?;
        assert_eq!(entry.last_status(), Some("Sunny"), "the status is kept");
        assert!(entry.last_weather().is_some(), "the weather is kept");
        assert!(
            entry.last_positionless_weather().is_some(),
            "the report of the weather is kept"
        );
        assert_eq!(
            entry.position(),
            Some(Position::new(35.0, -97.0)?),
            "the position stays"
        );
        assert_eq!(
            entry.last_position_report().map(AprsPosition::symbol),
            Some(AprsSymbol::CAR),
            "the report of the position stays"
        );
        assert_eq!(entry.packet_count(), 4, "every packet counts");
        Ok(())
    }
    #[test]
    fn a_new_station_takes_the_place_of_the_one_heard_longest_ago() -> TestResult {
        let mut stations = list(2, Duration::from_secs(60))?;
        let base = Instant::now();
        let first = Ax25Address::new("FIRST", 0)?;
        let second = Ax25Address::new("SECOND", 0)?;
        let third = Ax25Address::new("THIRD", 0)?;
        let data = position(35.0, -97.0)?;
        hear(&mut stations, &first, &data, base);
        hear(
            &mut stations,
            &second,
            &data,
            base + Duration::from_secs(10),
        );
        hear(&mut stations, &third, &data, base + Duration::from_secs(20));
        let recent: Vec<_> = stations.recent().iter().map(|e| e.address()).collect();
        assert_eq!(recent, [&third, &second], "the first station had to go");

        // A known station keeps its place and the later time.
        hear(&mut stations, &second, &data, base);
        let entry = stations.get(&second).ok_or("second station")?;
        assert_eq!(
            entry.last_heard(),
            base + Duration::from_secs(10),
            "the later time stays"
        );
        assert_eq!(stations.len(), 2, "a known station needs no new place");

        // A new station is listed even when the clock has gone back.
        hear(&mut stations, &first, &data, base);
        let recent: Vec<_> = stations.recent().iter().map(|e| e.address()).collect();
        assert_eq!(recent, [&third, &first], "the second station had to go");
        Ok(())
    }
    #[test]
    fn stations_expire_at_the_maximum_age() -> TestResult {
        let mut stations = list(2, Duration::from_secs(60))?;
        let base = Instant::now();
        let early = Ax25Address::new("EARLY", 0)?;
        let late = Ax25Address::new("LATE", 0)?;
        let data = position(35.0, -97.0)?;
        assert_eq!(stations.next_expiry(), None, "there is no station");
        hear(&mut stations, &early, &data, base + Duration::from_secs(10));
        hear(&mut stations, &late, &data, base + Duration::from_secs(20));
        for (seconds, expected, next) in [
            (0, 2, Some(70)),
            (69, 2, Some(70)),
            (70, 1, Some(80)),
            (79, 1, Some(80)),
            (80, 0, None),
        ] {
            stations.purge_expired(base + Duration::from_secs(seconds));
            assert_eq!(stations.len(), expected, "after {seconds} s");
            let next = next.map(|next| base + Duration::from_secs(next));
            assert_eq!(stations.next_expiry(), next, "after {seconds} s");
        }

        let mut immediate = list(1, Duration::ZERO)?;
        hear(&mut immediate, &early, &data, base + Duration::from_secs(1));
        immediate.purge_expired(base);
        assert_eq!(immediate.len(), 1, "an earlier time removes nothing");
        immediate.purge_expired(base + Duration::from_secs(1));
        assert!(immediate.is_empty(), "the maximum age is zero");
        Ok(())
    }
    #[test]
    fn nearby_stations_are_at_most_the_radius_away() -> TestResult {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1] {
            assert!(StationRadius::new(value).is_err(), "{value}");
        }
        let mut stations = list(3, Duration::from_secs(60))?;
        let now = Instant::now();
        let close = Ax25Address::new("CLOSE", 0)?;
        let far = Ax25Address::new("FAR", 0)?;
        let silent = Ax25Address::new("SILENT", 0)?;
        hear(&mut stations, &close, &position(35.01, -97.01)?, now);
        hear(&mut stations, &far, &position(40.0, -80.0)?, now);
        hear(
            &mut stations,
            &silent,
            &AprsData::from_bytes(b">Sunny")?,
            now,
        );
        let here = Position::new(35.0, -97.0)?;
        // CLOSE is 1.44 km away.
        for (kilometers, expected) in [(1.4, vec![]), (1.5, vec![&close])] {
            let nearby: Vec<_> = stations
                .nearby(here, StationRadius::new(kilometers)?)
                .map(StationEntry::address)
                .collect();
            assert_eq!(nearby, expected, "{kilometers}");
        }
        Ok(())
    }
}
