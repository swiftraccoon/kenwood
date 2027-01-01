//! The positions on the map, and the transmission of the own one.
//!
//! The own position leaves the radio only after `b` and `Y`, once for each
//! time.

use std::collections::VecDeque;
use std::time::Instant;

use aprs::AprsFrameHeader;
use aprs_station::AprsStation;
use ax25_codec::Ax25Address;
use kenwood_thd75::radio::live_gps::LiveGpsFix;
use kenwood_thd75::types::TncDataBand;
use kiss_link::{KissLinkError, PacketPort};
use nmea_codec::Position;

use crate::app::{App, AprsMode};
use crate::editor::{Action, Sheet};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// How far away `there` is and in which direction from true north, for example
/// `12.3 km  045 deg`.
pub(crate) fn range(here: Position, there: Position) -> String {
    let heading = here.bearing_degrees(there).map_or_else(
        || "n/a".into(),
        |degrees| format!("{:03.0} deg", degrees.round().rem_euclid(360.0)),
    );
    format!("{:.1} km  {heading}", here.distance_km(there))
}

/// Most own positions that are kept.
const LOCAL_CAPACITY: usize = 64;
/// Most received positions that are kept.
const STATION_CAPACITY: usize = 256;

/// A position on the map.
#[derive(Debug)]
pub(crate) struct Location {
    /// The station, `None` for the own radio.
    pub source: Option<Ax25Address>,
    pub position: Position,
    pub received: Instant,
}

/// All positions since the start of the program, the newest first.
#[derive(Debug, Default)]
pub(crate) struct Positions {
    fix: Option<LiveGpsFix>,
    pub local: VecDeque<Location>,
    pub stations: VecDeque<Location>,
}

impl Positions {
    /// The own position, if it is less than 10 seconds old.
    pub(crate) fn fresh(&self) -> Option<LiveGpsFix> {
        self.fix.filter(LiveGpsFix::is_fresh)
    }

    /// Take over the last position of the radio's GPS. The map gets it if the
    /// radio has moved. Returns whether it has.
    pub(crate) fn observe(&mut self, fix: Option<LiveGpsFix>) -> bool {
        self.fix = fix;
        let Some(fix) = self.fresh() else {
            return false;
        };
        let position = fix.fix().position();
        let moved = self
            .local
            .front()
            .is_none_or(|last| last.position != position);
        if moved {
            let now = Instant::now();
            self.local.push_front(Location {
                source: None,
                position,
                received: now.checked_sub(fix.age()).unwrap_or(now),
            });
            self.local.truncate(LOCAL_CAPACITY);
        }
        moved
    }

    /// Add a position that a station has sent.
    pub(crate) fn record(&mut self, source: Ax25Address, position: Position) {
        self.stations.push_front(Location {
            source: Some(source),
            position,
            received: Instant::now(),
        });
        self.stations.truncate(STATION_CAPACITY);
    }
}

/// The position, callsign and band that a preview showed. Only these are
/// transmitted: if one of them has changed since, nothing is.
#[derive(Clone, Debug)]
pub(crate) struct Beacon {
    fix: LiveGpsFix,
    source: Ax25Address,
    band: TncDataBand,
}

impl Beacon {
    /// Show what `Y` would transmit.
    pub(crate) fn preview(app: &App) -> Result<Sheet, Failure> {
        let fix = app
            .positions
            .fresh()
            .ok_or("There is no new GPS position. End APRS with a, then see page g.")?;
        let session = app
            .packet_activity
            .as_ref()
            .ok_or("APRS is not active. Start it with a.")?;
        let source = session.local.clone();
        let band = session.band;
        let lines = vec![
            format!("Transmit your position once from {source} on {band}?"),
            format!("Latitude, longitude     {}", fix.fix().position()),
            format!(
                "It is {} s old. With 10 s or more it is not sent.",
                fix.age().as_secs()
            ),
            "Everyone can receive it, and stations can put it on the Internet.".to_owned(),
            "No digipeater is asked to repeat it.".to_owned(),
        ];
        let beacon = Self { fix, source, band };
        beacon.check(app)?;
        Ok(Sheet::confirm(Action::Beacon(beacon), lines))
    }

    /// Whether the screen still shows what the preview showed.
    pub(crate) fn check(&self, app: &App) -> Result<(), Failure> {
        if app.aprs_mode != AprsMode::Active
            || app.positions.fresh() != Some(self.fix)
            || !app
                .packet_activity
                .as_ref()
                .is_some_and(|session| (session.band, &session.local) == (self.band, &self.source))
        {
            return Err("The position is too old or has changed. Press b again.".into());
        }
        Ok(())
    }

    /// Transmit the position, after everything was compared once more: with the
    /// station, with `band`, where it sends, and with `fix`, the last position
    /// from before APRS.
    pub(crate) async fn send<P: PacketPort<Error = KissLinkError>>(
        &self,
        station: &mut AprsStation<P>,
        band: TncDataBand,
        fix: Option<LiveGpsFix>,
    ) -> Result<String, Failure> {
        let header = station.config().header.as_ref();
        if !self.fix.is_fresh()
            || fix != Some(self.fix)
            || header.map(AprsFrameHeader::source) != Some(&self.source)
            || band != self.band
        {
            return Err("The position is too old or has changed. Nothing was sent.".into());
        }
        station.queue_position(self.fix.fix().position())?;
        station.flush().await?;
        Ok("The radio got your position to transmit. Nobody confirms its reception.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_has_kilometers_and_a_heading_of_three_digits() -> Result<(), Failure> {
        let here = Position::new(0.0, 179.0)?;
        for (latitude, longitude, expected) in [
            (0.0, -179.0, "222.4 km  090 deg"),
            (1.0, 179.0, "111.2 km  000 deg"),
            (1.0, 178.999, "111.2 km  000 deg"),
            (0.0, 179.0, "0.0 km  n/a"),
            (0.0, -1.0, "20015.1 km  n/a"),
        ] {
            assert_eq!(
                range(here, Position::new(latitude, longitude)?),
                expected,
                "{latitude}, {longitude}"
            );
        }
        Ok(())
    }

    #[test]
    fn history_evicts_the_oldest_and_preserves_the_latest() -> Result<(), Failure> {
        let mut positions = Positions::default();
        let station = |index: usize| Ax25Address::new(&format!("W{index}"), 0);
        for index in 0..300 {
            positions.record(station(index)?, Position::new(32.0, -82.0)?);
        }
        assert_eq!(positions.stations.len(), 256);
        assert_eq!(
            positions.stations.front().ok_or("no history")?.source,
            Some(station(299)?)
        );
        assert_eq!(
            positions.stations.back().ok_or("no history")?.source,
            Some(station(44)?)
        );
        Ok(())
    }
}
