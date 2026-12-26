// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The list of the stations that were heard, and its file.
//!
//! The file `heard.tsv` stands beside the settings. It is read and saved only
//! if the settings say so. Its times are in UTC.

use std::cmp::Reverse;
use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::str::FromStr;

use nmea_codec::Position;
use time::OffsetDateTime;

use crate::persistence::{FileError, read_file, save_file};

/// How many stations the list keeps.
const MAX_STATIONS: usize = 100;

/// A station that was heard.
#[derive(Debug, Clone)]
pub(crate) struct HeardStation {
    /// Its callsign, without spaces at the end.
    pub(crate) callsign: String,
    /// When its last transmission began, in UTC.
    pub(crate) last_heard: OffsetDateTime,
    /// How many transmissions of it were heard.
    pub(crate) stream_count: u32,
    /// Its last text.
    pub(crate) last_message: Option<String>,
    /// Its last position.
    pub(crate) last_gps: Option<Position>,
}

/// The last 100 stations that were heard.
#[derive(Debug, Default)]
pub(crate) struct HeardList {
    stations: Vec<HeardStation>,
}

impl HeardList {
    /// Counts a transmission that begins `now`. A new station takes the place
    /// of the one that was silent for the longest time, if the list is full.
    pub(crate) fn record_stream(&mut self, callsign: &str, now: OffsetDateTime) {
        if let Some(s) = self.stations.iter_mut().find(|s| s.callsign == callsign) {
            s.last_heard = now;
            s.stream_count = s.stream_count.saturating_add(1);
        } else {
            self.stations.push(HeardStation {
                callsign: callsign.to_owned(),
                last_heard: now,
                stream_count: 1,
                last_message: None,
                last_gps: None,
            });
        }
        self.evict_oldest();
    }

    /// Sets the last text of a station in the list.
    pub(crate) fn record_message(&mut self, callsign: &str, message: String) {
        if let Some(s) = self.stations.iter_mut().find(|s| s.callsign == callsign) {
            s.last_message = Some(message);
        }
    }

    /// Sets the last position of a station in the list.
    pub(crate) fn record_gps(&mut self, callsign: &str, position: Position) {
        if let Some(s) = self.stations.iter_mut().find(|s| s.callsign == callsign) {
            s.last_gps = Some(position);
        }
    }

    /// The stations, the last one that was heard first.
    pub(crate) fn recent(&self) -> Vec<&HeardStation> {
        let mut out: Vec<&HeardStation> = self.stations.iter().collect();
        out.sort_by_key(|station| Reverse(station.last_heard));
        out
    }

    /// Removes the stations that were silent for the longest time, until
    /// [`MAX_STATIONS`] are left.
    fn evict_oldest(&mut self) {
        while self.stations.len() > MAX_STATIONS {
            let Some((idx, _)) = self
                .stations
                .iter()
                .enumerate()
                .min_by_key(|(_, s)| s.last_heard)
            else {
                break;
            };
            let _removed = self.stations.remove(idx);
        }
    }

    /// The file, if the account has a configuration directory.
    fn path() -> Option<PathBuf> {
        let mut dir = dirs_next::config_dir()?;
        dir.push("sextant");
        Some(dir.join("heard.tsv"))
    }

    /// The text of the file, one line for each station: callsign, number of
    /// transmissions, last time in Unix seconds, latitude, longitude and text,
    /// with tabs between them. What is not known is empty. A tab or line end in
    /// the text becomes a space.
    fn serialize(&self) -> String {
        let mut body = String::new();
        for s in &self.stations {
            body.push_str(&s.callsign);
            body.push('\t');
            body.push_str(&s.stream_count.to_string());
            body.push('\t');
            body.push_str(&s.last_heard.unix_timestamp().to_string());
            body.push('\t');
            if let Some(position) = s.last_gps {
                let _w = write!(
                    body,
                    "{:.6}\t{:.6}",
                    position.latitude.degrees(),
                    position.longitude.degrees()
                );
            } else {
                body.push('\t');
            }
            body.push('\t');
            if let Some(msg) = &s.last_message {
                for ch in msg.chars() {
                    body.push(if matches!(ch, '\t' | '\n' | '\r') {
                        ' '
                    } else {
                        ch
                    });
                }
            }
            body.push('\n');
        }
        body
    }

    /// Reads the text of the file. Lines of another form are skipped.
    fn deserialize(raw: &str) -> Self {
        let mut list = Self {
            stations: raw.lines().filter_map(|line| line.parse().ok()).collect(),
        };
        list.evict_oldest();
        list
    }

    /// Reads the file. The list is empty if that fails.
    pub(crate) fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let Ok(raw) = read_file(&path) else {
            return Self::default();
        };
        Self::deserialize(&raw)
    }

    /// Replaces the file.
    pub(crate) fn save(&self) -> Result<(), FileError> {
        let path = Self::path().ok_or(FileError::NoConfigurationDirectory)?;
        save_file(&path, &self.serialize())
    }
}

/// Reads a line of the file.
impl FromStr for HeardStation {
    type Err = Box<dyn Error>;

    fn from_str(line: &str) -> Result<Self, Box<dyn Error>> {
        let fields: Vec<&str> = line.split('\t').collect();
        let [callsign, count, seconds, latitude, longitude, message] = *fields.as_slice() else {
            return Err("a station has six fields".into());
        };
        if callsign.is_empty() {
            return Err("a station has a callsign".into());
        }
        let last_gps = match (latitude, longitude) {
            ("", "") => None,
            (latitude, longitude) => Some(Position::new(latitude.parse()?, longitude.parse()?)?),
        };
        Ok(Self {
            callsign: callsign.to_owned(),
            last_heard: OffsetDateTime::from_unix_timestamp(seconds.parse()?)?,
            stream_count: count.parse()?,
            last_message: (!message.is_empty()).then(|| message.to_owned()),
            last_gps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    fn ts(secs: i64) -> Result<OffsetDateTime, Box<dyn Error>> {
        Ok(OffsetDateTime::from_unix_timestamp(secs)?)
    }

    #[test]
    fn each_transmission_of_a_station_is_counted() -> TestResult {
        let mut list = HeardList::default();
        let t0 = ts(1_800_000_000)?;
        list.record_stream("W1AW", t0);
        list.record_stream("W1AW", t0);
        let recent = list.recent();
        let first = recent.first().ok_or("no station recorded")?;
        assert_eq!(first.callsign, "W1AW");
        assert_eq!(first.stream_count, 2);
        assert_eq!(first.last_heard, t0, "time");
        Ok(())
    }

    #[test]
    fn the_last_station_comes_first() -> TestResult {
        let mut list = HeardList::default();
        list.record_stream("OLD", ts(1_800_000_000)?);
        list.record_stream("NEW", ts(1_800_000_001)?);
        let recent = list.recent();
        let first = recent.first().ok_or("empty")?;
        assert_eq!(first.callsign, "NEW", "the last station");
        Ok(())
    }

    #[test]
    fn a_station_has_its_last_text() -> TestResult {
        let mut list = HeardList::default();
        list.record_stream("W1AW", ts(1_800_000_000)?);
        list.record_message("W1AW", "CQ".into());
        let recent = list.recent();
        let first = recent.first().ok_or("empty")?;
        assert_eq!(first.last_message.as_deref(), Some("CQ"));
        Ok(())
    }

    #[test]
    fn the_file_keeps_everything() -> TestResult {
        let mut list = HeardList::default();
        let t0 = ts(1_800_000_000)?;
        list.record_stream("W1AW", t0);
        list.record_stream("W1AW", t0);
        list.record_message("W1AW", "CQ TEST".into());
        let sent_from = Position::new(40.500_125, -60.250_250)?;
        list.record_gps("W1AW", sent_from);
        list.record_stream("N0CALL", ts(1_800_000_100)?);

        let restored = HeardList::deserialize(&list.serialize());
        let recent = restored.recent();
        assert_eq!(recent.len(), 2, "both stations");
        let w1aw = recent
            .iter()
            .find(|s| s.callsign == "W1AW")
            .ok_or("W1AW is missing")?;
        assert_eq!(w1aw.stream_count, 2, "transmissions");
        assert_eq!(w1aw.last_heard, t0, "time");
        assert_eq!(w1aw.last_message.as_deref(), Some("CQ TEST"), "text");
        assert_eq!(w1aw.last_gps, Some(sent_from), "position");
        Ok(())
    }

    #[test]
    fn lines_of_another_form_are_skipped() {
        for line in [
            "W1AW\t3",
            "W1AW\t3\t\t\t\t",
            "W1AW\tmany\t1800000000\t\t\t",
            "\t3\t1800000000\t\t\t",
            "W1AW\t3\t1800000000\t40.5\t\t",
            "W1AW\t3\t1800000000\t91.0\t0.0\t",
            "W1AW\t3\t1800000000\t\t\tCQ\textra",
        ] {
            let list = HeardList::deserialize(&format!("{line}\nN0CALL\t1\t1800000000\t\t\t\n"));
            let callsigns: Vec<&str> = list.recent().iter().map(|s| s.callsign.as_str()).collect();
            assert_eq!(callsigns, ["N0CALL"], "{line:?}");
        }
    }

    #[test]
    fn a_file_with_too_many_stations_keeps_the_latest() -> TestResult {
        let raw: String = (0..=MAX_STATIONS)
            .map(|n| format!("N{n}\t1\t{}\t\t\t\n", 1_800_000_000 + n))
            .fold(String::new(), |text, line| text + &line);
        let list = HeardList::deserialize(&raw);
        let recent = list.recent();
        assert_eq!(recent.len(), MAX_STATIONS, "stations");
        let oldest = recent.last().ok_or("empty")?;
        assert_eq!(oldest.callsign, "N1", "the oldest one that is left");
        Ok(())
    }

    #[test]
    fn tabs_and_line_ends_of_a_text_are_saved_as_spaces() -> TestResult {
        let mut list = HeardList::default();
        list.record_stream("W1AW", ts(1_800_000_000)?);
        list.record_message("W1AW", "a\tb\nc".into());
        let restored = HeardList::deserialize(&list.serialize());
        let recent = restored.recent();
        let first = recent.first().ok_or("the station is missing")?;
        assert_eq!(first.last_message.as_deref(), Some("a b c"), "text");
        Ok(())
    }
}
