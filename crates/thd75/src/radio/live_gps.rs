//! The position that the radio's GPS receiver reports on the CAT connection.
//!
//! Switch the receiver and its PC output on, and select GGA and RMC. The
//! sentences then arrive between the replies to commands. A position never
//! causes a transmission.

use std::time::Duration;

use kenwood_transport::Transport;
use nmea_codec::{Fix, FixReader, Sentence, UtcTime};
use tokio::time::Instant;

use super::Radio;

/// How long a position counts as the present one.
const FRESH_TIME: Duration = Duration::from_secs(10);

/// A measured position of the radio, and when it came.
///
/// A copy grows old as the original does.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct LiveGpsFix {
    fix: Fix,
    received: Instant,
}

impl LiveGpsFix {
    /// Returns the position and what the receiver reported with it.
    ///
    /// Altitude and satellites come from GGA sentences; speed, course and date from
    /// RMC sentences.
    #[must_use]
    pub const fn fix(&self) -> Fix {
        self.fix
    }

    /// Returns how long ago the first sentence of this moment came.
    #[must_use]
    pub fn age(&self) -> Duration {
        self.received.elapsed()
    }

    /// Returns whether it came less than ten seconds ago.
    #[must_use]
    pub fn is_fresh(&self) -> bool {
        self.age() < FRESH_TIME
    }
}

impl<T: Transport> Radio<T> {
    /// Returns how many GGA and RMC sentences came on this connection, with or
    /// without a position.
    ///
    /// The count starts again when the connection is opened again, and when the
    /// receiver or its output is found to be off.
    #[must_use]
    pub const fn gps_report_count(&self) -> u64 {
        self.live_gps.reports
    }

    /// Returns the position of the radio from the sentences that came between the
    /// replies to commands.
    ///
    /// Returns `None` if no position came in the last ten seconds, if the last GGA
    /// and RMC sentences do not agree or one of them has no fix, and after the
    /// connection failed. This does no I/O.
    #[must_use]
    pub fn live_gps_fix(&self) -> Option<LiveGpsFix> {
        if self.cat_recovery_required() || self.desynced {
            return None;
        }
        self.live_gps.fix().filter(LiveGpsFix::is_fresh)
    }
}

/// The sentences of the present moment.
#[derive(Default)]
pub(super) struct FixCache {
    sentences: FixReader,
    /// The time in the sentences, and when the first of them came. A sentence that
    /// comes again does not make an old position new.
    moment: Option<(UtcTime, Instant)>,
    reports: u64,
}

impl FixCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes a line that begins with `$`, and returns whether it was one. None of
    /// them is a reply to a command or a notification.
    pub(super) fn consume(&mut self, frame: &[u8]) -> bool {
        if !frame.starts_with(b"$") {
            return false;
        }
        match Sentence::parse(frame) {
            Ok(sentence @ (Sentence::Gga(_) | Sentence::Rmc(_))) => {
                self.reports = self.reports.saturating_add(1);
                self.sentences.push(&sentence);
                if let Some(time) = self.sentences.time()
                    && self.moment.is_none_or(|(last, _)| last != time)
                {
                    self.moment = Some((time, Instant::now()));
                }
            }
            // It may have said that the fix is gone.
            Err(_) if matches!(frame.get(3..6), Some(b"GGA" | b"RMC")) => self.sentences.clear(),
            Ok(_) | Err(_) => {}
        }
        true
    }

    fn fix(&self) -> Option<LiveGpsFix> {
        let (_, received) = self.moment?;
        let fix = self.sentences.fix()?;
        Some(LiveGpsFix { fix, received })
    }
}

#[cfg(test)]
mod tests {
    use kenwood_transport::MockTransport;
    use nmea_codec::{FixKind, NmeaError, RawSentence};

    use super::*;
    use crate::types::Band;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const GGA: &str = "GPGGA,120000.00,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,";
    const RMC: &str = "GNRMC,120000,A,0100.000,S,00200.000,W,3.5,180,010126,,,A";

    fn sentence(body: &str) -> Result<String, NmeaError> {
        RawSentence::new(body).map(|sentence| sentence.to_string())
    }

    #[tokio::test(start_paused = true)]
    async fn idle_and_command_frames_merge_without_extending_lifetime() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(GGA)?).into_bytes(),
        );
        let mut radio = Radio::new(mock);
        let _model = radio.identify().await?;
        let first = radio.live_gps_fix().ok_or("missing command fix")?.fix();
        assert_eq!(first.satellites(), Some(8));
        assert_eq!(first.speed_knots(), None);
        tokio::time::advance(Duration::from_secs(6)).await;
        radio
            .transport
            .queue_read(format!("{}\r\nBY 0,1\r", sentence(RMC)?).into_bytes());
        let mut monitor = radio.monitor();
        let _event = monitor.next_event().await?;
        let live = monitor.live_gps_fix().ok_or("missing monitor fix")?;
        assert_eq!(live.age(), Duration::from_secs(6));
        let fix = live.fix();
        assert_eq!(fix.kind(), Some(FixKind::Autonomous));
        assert_eq!(fix.altitude_meters(), Some(12.5));
        assert_eq!(fix.course_degrees(), Some(180.0));
        assert_eq!(fix.speed_knots(), Some(3.5));
        assert_eq!(fix.position().to_string(), "-1.000000, -2.000000");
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
            format!("{}\r\nID TH-D75\r", sentence(GGA)?).into_bytes(),
        );
        mock.expect(b"GP\r", b"GP 1,0\r");
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(RMC)?).into_bytes(),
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

    #[tokio::test(start_paused = true)]
    async fn a_command_without_a_reply_hides_the_position() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(
            b"ID\r",
            format!("{}\r\nID TH-D75\r", sentence(GGA)?).into_bytes(),
        );
        mock.expect_hang(b"SQ 0\r");
        let mut radio = Radio::new(mock);
        let _model = radio.identify().await?;
        assert!(radio.live_gps_fix().is_some(), "missing command fix");
        let silent = radio.get_squelch(Band::A).await;
        assert!(silent.is_err(), "{silent:?}");
        let cached = radio.live_gps.fix().ok_or("the sentences are kept")?;
        assert!(cached.is_fresh(), "after {:?}", cached.age());
        assert!(radio.live_gps_fix().is_none(), "nothing else may come in");
        radio.transport.assert_complete();
        Ok(())
    }

    #[test]
    fn invalid_and_conflicting_sentences_drop_the_position() -> TestResult {
        for rejected in [
            sentence("GPRMC,120000,V,,,,,,,010126,,,N")?,
            sentence("GPGGA,120000,0100.000,S,00200.000,W,8,08,1.0,12.5,M,1.0,M,,")?,
            sentence("GNRMC,120000,A,0100.000,S,00200.000,W,3.5,180,010126,,,M")?,
            sentence("GNRMC,120000,A,0100.000,N,00200.000,W,3.5,180,010126,,,A")?,
            format!("${GGA}*ZZ"),
        ] {
            let mut cache = FixCache::default();
            assert!(
                cache.consume(sentence(GGA)?.as_bytes()),
                "GGA belongs to GPS"
            );
            assert!(cache.fix().is_some(), "missing initial GGA");
            assert!(
                cache.consume(rejected.as_bytes()),
                "rejected NMEA reached CAT"
            );
            assert!(cache.fix().is_none(), "stale position for {rejected}");
        }
        Ok(())
    }

    #[test]
    fn an_unreadable_sentence_of_another_kind_leaves_the_position() -> TestResult {
        let mut cache = FixCache::default();
        assert!(cache.consume(sentence(GGA)?.as_bytes()), "a GPS sentence");
        assert!(cache.consume(b"$GPGSV,1,1,00*ZZ"), "a line of the receiver");
        assert!(cache.fix().is_some(), "GSV says nothing about the position");
        assert_eq!(cache.reports, 1);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_position_that_comes_again_is_not_new() -> TestResult {
        let mut cache = FixCache::default();
        let gga = sentence(GGA)?;
        let _taken = cache.consume(gga.as_bytes());
        for between in [
            format!("${RMC}*ZZ"),
            "$GPGSV,1,1,00*79".to_owned(),
            "$GPGSV,1,1,00*ZZ".to_owned(),
        ] {
            tokio::time::advance(Duration::from_secs(3)).await;
            assert!(cache.consume(between.as_bytes()), "{between}");
            let _taken = cache.consume(gga.as_bytes());
            let live = cache.fix().ok_or("the position came again")?;
            assert!(live.is_fresh(), "after {:?}", live.age());
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        let live = cache.fix().ok_or("the position is still there")?;
        assert!(!live.is_fresh(), "after {:?}", live.age());
        assert_eq!(cache.reports, 4, "only sentences that could be read count");
        Ok(())
    }
}
