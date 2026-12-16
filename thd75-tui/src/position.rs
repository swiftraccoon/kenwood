//! Session-only position history and single-use RF position requests.

use std::collections::VecDeque;
use std::time::Instant;

use kenwood_thd75::radio::live_gps::LiveGpsFix;
use kenwood_thd75::types::TncDataBand;
use kenwood_thd75::{AprsClient, Ax25Address, Latitude, Longitude, PositionReportText};
use kenwood_transport::Transport;

use crate::app::{App, AprsMode, AprsStationCache};
use crate::editor::{Action, Sheet};

type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    lat: Latitude,
    lon: Longitude,
}

impl Point {
    fn new(lat: f64, lon: f64) -> Result<Self, Failure> {
        Ok(Self {
            lat: Latitude::new(lat)?,
            lon: Longitude::new(lon)?,
        })
    }

    pub(crate) fn station(station: &AprsStationCache) -> Option<Self> {
        Self::new(station.latitude?, station.longitude?).ok()
    }

    pub(crate) fn coordinates(self) -> String {
        format!(
            "{:.5} / {:.5}",
            self.lat.as_degrees(),
            self.lon.as_degrees()
        )
    }

    /// Great-circle distance in kilometers and initial bearing clockwise from
    /// true north. Coincident and antipodal points have no unique heading.
    pub(crate) fn range(self, target: Self) -> (f64, Option<f64>) {
        let (a, b) = (
            self.lat.as_degrees().to_radians(),
            target.lat.as_degrees().to_radians(),
        );
        let delta = (target.lon.as_degrees() - self.lon.as_degrees()).to_radians();
        let east = delta.sin() * b.cos();
        let north = a.cos().mul_add(b.sin(), -a.sin() * b.cos() * delta.cos());
        let dot = a.sin().mul_add(b.sin(), a.cos() * b.cos() * delta.cos());
        let cross = east.hypot(north);
        let degrees = (cross > 1e-12).then(|| east.atan2(north).to_degrees().rem_euclid(360.0));
        (6_371.0 * cross.atan2(dot), degrees)
    }

    pub(crate) fn label(self, target: Self) -> String {
        let (km, degrees) = self.range(target);
        let heading = degrees.map_or_else(
            || "n/a".into(),
            |v| format!("{:03.0} deg", v.round().rem_euclid(360.0)),
        );
        format!("{km:.1} km  {heading}")
    }
}

#[derive(Debug)]
pub(crate) struct Location {
    pub source: Option<String>,
    pub point: Point,
    pub received: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct Positions {
    fix: Option<LiveGpsFix>,
    pub local: VecDeque<Location>,
    pub stations: VecDeque<Location>,
}

impl Positions {
    pub(crate) fn fresh(&self) -> Option<LiveGpsFix> {
        self.fix.filter(|fix| fix.is_fresh())
    }

    pub(crate) fn observe(&mut self, fix: Option<LiveGpsFix>) {
        self.fix = fix;
        if let Some(fix) = self.fresh()
            && let Ok(point) = Point::new(fix.latitude_degrees(), fix.longitude_degrees())
            && self.local.front().is_none_or(|last| last.point != point)
        {
            let now = Instant::now();
            self.local.push_front(Location {
                source: None,
                point,
                received: now.checked_sub(fix.age()).unwrap_or(now),
            });
            self.local.truncate(64);
        }
    }

    pub(crate) fn record(&mut self, source: String, lat: Latitude, lon: Longitude) {
        self.stations.push_front(Location {
            source: Some(source),
            point: Point { lat, lon },
            received: Instant::now(),
        });
        self.stations.truncate(256);
    }
}

/// Bind the reviewed coordinates to the actual station and the exact fix
/// handed from CAT to this KISS session. No query responder receives it.
#[derive(Clone, Debug)]
pub(crate) struct Beacon {
    fix: LiveGpsFix,
    point: Point,
    source: Ax25Address,
    band: TncDataBand,
}

impl Beacon {
    pub(crate) fn preview(app: &App) -> Result<Sheet, Failure> {
        let fix = app
            .positions
            .fresh()
            .ok_or("No current fix. Leave APRS and check GPS and PC output.")?;
        let point = Point::new(fix.latitude_degrees(), fix.longitude_degrees())?;
        let session = app.packet_activity.as_ref().ok_or("Start APRS first.")?;
        let source = session.local.clone().ok_or("No APRS station identity.")?;
        let band = session.band;
        let lines = vec![
            format!("Transmit one public APRS position from {source} on {band}?"),
            format!("Latitude / longitude    {}", point.coordinates()),
            format!(
                "Fix age {} s. Transmission requires a fix under 10 s.",
                fix.age().as_secs()
            ),
            "No requested digipeaters. Other stations can publish this location.".to_owned(),
            "Y transmits once. Esc cancels.".to_owned(),
        ];
        let beacon = Self {
            fix,
            point,
            source,
            band,
        };
        beacon.check(app)?;
        Ok(Sheet::confirm(Action::Beacon(beacon), lines))
    }

    pub(crate) fn check(&self, app: &App) -> Result<(), Failure> {
        if app.aprs_mode != AprsMode::Active
            || app.positions.fresh() != Some(self.fix)
            || !app.packet_activity.as_ref().is_some_and(|session| {
                session.band == self.band && session.local.as_ref() == Some(&self.source)
            })
        {
            return Err("Position or session changed. Check the fix and review again.".into());
        }
        Ok(())
    }

    pub(crate) async fn send(
        &self,
        client: &mut AprsClient<impl Transport>,
        fix: Option<LiveGpsFix>,
    ) -> Result<String, Failure> {
        let config = client.config();
        if !self.fix.is_fresh()
            || fix != Some(self.fix)
            || config.source() != Some(&self.source)
            || config.data_band() != self.band
            || config.auto_query_response()
            || config.auto_ack()
            || config.digipeater_path() != &kenwood_thd75::DigipeaterPath::empty()
        {
            return Err("Stale fix or changed APRS session. Position withheld.".into());
        }
        client
            .beacon_position(
                self.point.lat,
                self.point.lon,
                &PositionReportText::default(),
            )
            .await?;
        Ok("One APRS position submitted to the TNC. RF delivery is unconfirmed.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_uses_short_dateline_path_and_true_north() -> Result<(), Failure> {
        let origin = Point::new(0.0, 179.0)?;
        let (distance, heading) = origin.range(Point::new(0.0, -179.0)?);
        assert!(
            (distance - 222.39).abs() < 0.01,
            "wrong dateline range {distance}"
        );
        assert_eq!(heading, Some(90.0));
        assert_eq!(origin.range(Point::new(1.0, 179.0)?).1, Some(0.0));
        assert_eq!(origin.range(origin).1, None);
        assert_eq!(origin.range(Point::new(0.0, -1.0)?).1, None);
        Ok(())
    }

    #[test]
    fn history_evicts_the_oldest_and_preserves_the_latest() -> Result<(), Failure> {
        let mut positions = Positions::default();
        for index in 0..300 {
            positions.record(
                index.to_string(),
                Latitude::new(32.0)?,
                Longitude::new(-82.0)?,
            );
        }
        assert_eq!(positions.stations.len(), 256);
        assert_eq!(
            positions
                .stations
                .front()
                .ok_or("no history")?
                .source
                .as_deref(),
            Some("299")
        );
        assert_eq!(
            positions
                .stations
                .back()
                .ok_or("no history")?
                .source
                .as_deref(),
            Some("44")
        );
        Ok(())
    }
}
