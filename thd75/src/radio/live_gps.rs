//! Live GGA and RMC reception on the CAT stream.
//!
//! Enable the receiver and PC output and select GGA and RMC. Command
//! exchanges and idle monitoring both consume complete NMEA frames. A fix
//! never triggers a beacon or a response to a position query.

use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::Instant;

use super::Radio;
use crate::sdcard::gps_log::{
    self, GgaFixQuality, GpsLogSentence, LatLon, RmcMode, RmcNavigationStatus, UtcTime,
};

/// A measured radio position and optional observations for the same UTC instant.
///
/// Times are local receipt times. Keeping a copy does not extend its lifetime.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct LiveGpsFix {
    position: LatLon,
    received: Instant,
    quality: Option<GgaFixQuality>,
    satellites: Option<u8>,
    altitude: Option<f64>,
    speed: Option<f64>,
    course: Option<f64>,
}

impl LiveGpsFix {
    /// Signed degrees north of the equator, inclusive range -90 through 90.
    #[must_use]
    pub const fn latitude_degrees(self) -> f64 {
        self.position.latitude_degrees()
    }

    /// Signed degrees east of Greenwich, inclusive range -180 through 180.
    #[must_use]
    pub const fn longitude_degrees(self) -> f64 {
        self.position.longitude_degrees()
    }

    /// Measured GGA quality code (1 through 5), absent on RMC alone.
    #[must_use]
    pub fn quality(self) -> Option<u8> {
        self.quality.map(GgaFixQuality::as_raw)
    }

    /// Count of satellites used by the receiver, if present in GGA.
    #[must_use]
    pub const fn satellites(self) -> Option<u8> {
        self.satellites
    }

    /// GGA altitude above mean sea level in meters, if present.
    #[must_use]
    pub const fn altitude_meters(self) -> Option<f64> {
        self.altitude
    }

    /// RMC speed over ground in knots, if present.
    #[must_use]
    pub const fn speed_knots(self) -> Option<f64> {
        self.speed
    }

    /// RMC course over ground in degrees true, if present.
    #[must_use]
    pub const fn course_degrees(self) -> Option<f64> {
        self.course
    }

    /// Elapsed time since the first observation of this UTC fix.
    #[must_use]
    pub fn age(self) -> Duration {
        self.received.elapsed()
    }

    /// Whether fewer than ten seconds have passed since receipt.
    #[must_use]
    pub fn is_fresh(self) -> bool {
        self.age() < Duration::from_secs(10)
    }
}

impl<T: Transport> Radio<T> {
    /// Number of checksum-valid, parsed GGA and RMC reports on the current
    /// CAT connection, including reports without a position. The counter
    /// saturates and resets on reconnect or disabled receiver or PC output.
    #[must_use]
    pub const fn gps_report_count(&self) -> u64 {
        self.live_gps.reports
    }

    /// Latest measured fix under ten seconds old on this CAT connection.
    ///
    /// Returns `None` after a bad fix, a disconnected stream or a disabled
    /// GPS output. Reads no bytes and never changes the GPS settings.
    #[must_use]
    pub fn live_gps_fix(&self) -> Option<LiveGpsFix> {
        if self.cat_recovery_required() || self.desynced {
            return None;
        }
        self.live_gps.fix.filter(|fix| fix.is_fresh())
    }
}

#[derive(Default)]
pub(super) struct FixCache {
    epoch: Option<String>,
    fix: Option<LiveGpsFix>,
    reports: u64,
}

impl FixCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    // Keep all NMEA out of the CAT parser, diagnostic traces and notification queue.
    pub(super) fn consume(&mut self, frame: &[u8]) -> bool {
        if !frame.starts_with(b"$") {
            return false;
        }
        if !matches!(frame.get(3..6), Some(b"RMC" | b"GGA")) {
            return true;
        }
        let Some(sentence) = std::str::from_utf8(frame)
            .ok()
            .and_then(|line| gps_log::parse_sentence(line).ok())
        else {
            self.fix = None;
            return true;
        };
        if !matches!(sentence, GpsLogSentence::Unmodeled(_)) {
            self.reports = self.reports.saturating_add(1);
        }
        match sentence {
            GpsLogSentence::Gga(data) => {
                let valid = matches!(data.quality().as_raw(), 1..=5);
                if let Some(fix) = self.update(data.utc_time(), data.position(), valid) {
                    fix.satellites = data.satellites();
                    fix.quality = Some(data.quality());
                    fix.altitude = data.altitude_meters();
                }
            }
            GpsLogSentence::Rmc(data) => {
                let valid = data.status().is_active()
                    && !matches!(
                        data.mode(),
                        Some(
                            RmcMode::Estimated
                                | RmcMode::Invalid
                                | RmcMode::Manual
                                | RmcMode::Simulator
                        )
                    )
                    && !matches!(
                        data.navigation_status(),
                        Some(RmcNavigationStatus::Unsafe | RmcNavigationStatus::Invalid)
                    );
                if let Some(fix) = self.update(data.utc_time(), data.position(), valid) {
                    fix.speed = data.speed_knots();
                    fix.course = data.course_degrees();
                }
            }
            GpsLogSentence::Unmodeled(_) => {}
        }
        true
    }

    fn update(
        &mut self,
        time: Option<&UtcTime>,
        position: Option<LatLon>,
        valid: bool,
    ) -> Option<&mut LiveGpsFix> {
        let Some(time) = time else {
            self.fix = None;
            return None;
        };
        let raw = time.as_str();
        let key = if raw.contains('.') {
            raw.trim_end_matches('0').trim_end_matches('.')
        } else {
            raw
        };
        // A void or contradictory sentence invalidates its entire epoch.
        // Repeated timestamps cannot make an old position fresh again.
        if self.epoch.as_deref() != Some(key) {
            self.epoch = Some(key.to_owned());
            self.fix = position.map(|position| LiveGpsFix {
                position,
                received: Instant::now(),
                satellites: None,
                altitude: None,
                quality: None,
                course: None,
                speed: None,
            });
        }
        if !valid || self.fix.map(|fix| fix.position) != position {
            self.fix = None;
        }
        self.fix.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const GGA: &str = "GPGGA,120000.00,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,";
    const RMC: &str = "GNRMC,120000,A,0100.000,S,00200.000,W,3.5,180,010126,,,A";

    fn sentence(body: &str) -> String {
        let checksum = body.bytes().fold(0, |a, b| a ^ b);
        format!("${body}*{checksum:02X}")
    }

    #[tokio::test(start_paused = true)]
    async fn idle_and_command_frames_merge_without_extending_lifetime() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(GGA)).into_bytes(),
        );
        let mut radio = Radio::new(mock);
        let _model = radio.identify().await?;
        let first = radio.live_gps_fix().ok_or("missing command fix")?;
        assert_eq!(first.satellites(), Some(8));
        assert_eq!(first.speed_knots(), None);
        tokio::time::advance(Duration::from_secs(6)).await;
        radio
            .transport
            .queue_read(format!("{}\r\nBY 0,1\r", sentence(RMC)).into_bytes());
        let mut monitor = radio.monitor();
        let _event = monitor.next_event().await?;
        let fix = monitor.live_gps_fix().ok_or("missing monitor fix")?;
        assert_eq!(fix.quality(), Some(1));
        assert_eq!(fix.altitude_meters(), Some(12.5));
        assert_eq!(fix.course_degrees(), Some(180.0));
        assert_eq!(fix.speed_knots(), Some(3.5));
        assert!((fix.latitude_degrees() + 1.0).abs() < f64::EPSILON, "south");
        assert!((fix.longitude_degrees() + 2.0).abs() < f64::EPSILON, "west");
        tokio::time::advance(Duration::from_secs(4)).await;
        assert!(
            monitor.live_gps_fix().is_none(),
            "duplicate refreshed stale time"
        );
        assert_eq!(radio.gps_report_count(), 2);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn disabling_output_or_reconnecting_forgets_the_last_location() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(GGA)).into_bytes(),
        );
        mock.expect(b"GP\r", b"GP 1,0\r");
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(RMC)).into_bytes(),
        );
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let _model = radio.identify().await?;
        assert!(radio.live_gps_fix().is_some(), "initial GGA lost");
        let _settings = radio.get_gps_settings().await?;
        assert!(radio.live_gps_fix().is_none(), "receiver output disabled");
        let _model = radio.identify().await?;
        assert!(radio.live_gps_fix().is_some(), "RMC lost");
        radio.reconnect().await?;
        assert!(
            radio.live_gps_fix().is_none(),
            "old location crossed a reconnect"
        );
        assert_eq!(radio.gps_report_count(), 0);
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[test]
    fn invalid_and_conflicting_sentences_drop_the_position() {
        for rejected in [
            sentence("GPRMC,120000,V,,,,,,,010126,,,N"),
            sentence("GPGGA,120000,0100.000,S,00200.000,W,8,08,1.0,12.5,M,1.0,M,,"),
            sentence("GNRMC,120000,A,0100.000,S,00200.000,W,3.5,180,010126,,,M"),
            sentence("GNRMC,120000,A,0100.000,N,00200.000,W,3.5,180,010126,,,A"),
            format!("${GGA}*ZZ"),
        ] {
            let mut cache = FixCache::default();
            assert!(
                cache.consume(sentence(GGA).as_bytes()),
                "GGA belongs to GPS"
            );
            assert!(cache.fix.is_some(), "missing initial GGA");
            assert!(
                cache.consume(rejected.as_bytes()),
                "rejected NMEA reached CAT"
            );
            assert!(cache.fix.is_none(), "stale position for {rejected}");
        }
    }
}
