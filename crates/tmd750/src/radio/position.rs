//! Where the radio is, by its GPS receiver.

use std::time::Duration;

use kenwood_transport::Transport;
use nmea_codec::{Fix, FixReader, Sentence};
use tokio::time::Instant;

use super::Radio;
use crate::error::Error;
use crate::pc_output::PcOutput;
use crate::types::{GpsSettings, NmeaSentence, NmeaSentences};

/// How long [`Radio::read_position`] waits for the data of the GPS receiver. It
/// comes once a second.
pub const POSITION_TIMEOUT: Duration = Duration::from_secs(5);

impl<T: Transport> Radio<T> {
    /// Read where the radio is, with its altitude, speed and course and the time,
    /// or `None` while its GPS receiver has no fix.
    ///
    /// [`TmD750::read_position`](crate::TmD750::read_position) does the same and
    /// makes the connection too.
    ///
    /// The radio has no command for this. It is told to send the data of its
    /// receiver to the computer, and what was set before is put back when the data
    /// has come. The data goes to the port that Menu 982 names
    /// ([`Setting::GpsOutputInterface`](crate::Setting::GpsOutputInterface)), so
    /// this connection has to be on that one. Await the call to its end: when its
    /// future is dropped, or the connection fails, the radio goes on sending
    /// ([`Self::set_gps_settings`]). Other lines that the radio sends meanwhile are
    /// kept for [`Self::next_output`].
    ///
    /// To follow the position, turn the output on and call this again and again.
    /// It then changes nothing, and waits for the next position, which comes once
    /// a second:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::types::GpsSettings;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?.connect().await?;
    /// let before = radio.get_gps_settings().await?;
    /// let on = GpsSettings {
    ///     gps_enabled: true,
    ///     pc_output: true,
    /// };
    /// radio.set_gps_settings(on).await?;
    /// for _ in 0..60 {
    ///     match radio.read_position().await? {
    ///         Some(fix) => println!("{fix}"),
    ///         None => println!("The receiver has no fix yet"),
    ///     }
    /// }
    /// radio.set_gps_settings(before).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`Fix`] is a type of [`nmea-codec`], which also reads the GPS logs (`.nme`)
    /// of a microSD card.
    ///
    /// [`nmea-codec`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec
    ///
    /// # Errors
    ///
    /// Returns [`Error::GpsOff`] when the receiver is off, [`Error::NoGpsData`]
    /// when nothing came within [`POSITION_TIMEOUT`], and the
    /// [errors of every command](Self#errors).
    pub async fn read_position(&mut self) -> Result<Option<Fix>, Error> {
        let settings = self.get_gps_settings().await?;
        if !settings.gps_enabled {
            return Err(Error::GpsOff);
        }
        let sentences = self.get_gps_sentences().await?;
        let fix = self.turn_output_on_and_receive(settings, sentences).await;
        let put_back = self.put_output_back(settings, sentences).await;
        let fix = fix?;
        put_back?;
        Ok(fix)
    }

    async fn turn_output_on_and_receive(
        &mut self,
        settings: GpsSettings,
        sentences: NmeaSentences,
    ) -> Result<Option<Fix>, Error> {
        let needed = needed(sentences);
        if needed != sentences {
            self.set_gps_sentences(needed).await?;
        }
        if !settings.pc_output {
            let on = GpsSettings {
                pc_output: true,
                ..settings
            };
            self.set_gps_settings(on).await?;
        }
        self.receive_fix().await
    }

    /// Wait for both sentences of the same second. When the time is over, one is
    /// enough.
    async fn receive_fix(&mut self) -> Result<Option<Fix>, Error> {
        let end = Instant::now() + POSITION_TIMEOUT;
        let mut receiver = FixReader::new();
        while !receiver.is_complete()
            && Instant::now() < end
            && let Ok(output) = tokio::time::timeout_at(end, self.receive_output()).await
        {
            let output = output?;
            if let PcOutput::Sentence(sentence) = &output {
                receiver.push(sentence);
            }
            self.keep(output);
        }
        if receiver.is_empty() {
            return Err(Error::NoGpsData {
                timeout: POSITION_TIMEOUT,
            });
        }
        Ok(receiver.fix())
    }

    /// Put back what [`Self::turn_output_on_and_receive`] has changed, and leave
    /// out the sentences that only it asked for.
    async fn put_output_back(
        &mut self,
        settings: GpsSettings,
        sentences: NmeaSentences,
    ) -> Result<(), Error> {
        if !settings.pc_output {
            self.set_gps_settings(settings).await?;
            self.output.retain(|output| {
                !matches!(
                    output,
                    PcOutput::Sentence(Sentence::Gga(_) | Sentence::Rmc(_))
                )
            });
        }
        if needed(sentences) != sentences {
            self.set_gps_sentences(sentences).await?;
        }
        Ok(())
    }
}

/// `sentences` with the two that make a [`Fix`].
const fn needed(sentences: NmeaSentences) -> NmeaSentences {
    sentences.with(NmeaSentence::Gga).with(NmeaSentence::Rmc)
}

#[cfg(test)]
mod tests {
    use kenwood_transport::MockTransport;

    use crate::error::ProtocolError;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const GGA: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
    const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
    /// The same receiver a second earlier.
    const EARLIER_RMC: &str =
        "$GPRMC,123518,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6B";
    const NO_FIX: [&str; 2] = ["$GNGGA,,,,,,0,00,99.99,,,,,,*56", "$GNRMC,,V,,,,,,,,,,N*4D"];
    const PACKET: &str = "N0CALL>APRS:>text";

    /// A radio that answers `readings`, then identifies itself, and takes `writes`,
    /// each with an echo and a readback. After the last one it sends `lines`, and
    /// then it takes `undone`.
    fn radio(
        readings: [&str; 2],
        writes: &[&str],
        lines: &[&str],
        undone: &[&str],
    ) -> Radio<MockTransport> {
        let mut transport = MockTransport::new();
        let lines = lines.join("\r\n") + "\r\n";
        let write = |transport: &mut MockTransport, write: &str, after: &str| {
            let query = write.split(' ').next().unwrap_or_default();
            transport.expect(
                format!("{write}\r").as_bytes(),
                format!("{write}\r").as_bytes(),
            );
            transport.expect(
                format!("{query}\r").as_bytes(),
                format!("{write}\r{after}").as_bytes(),
            );
        };
        let [gps, sentences] = readings;
        transport.expect(b"GP\r", format!("{gps}\r").as_bytes());
        let after = if writes.is_empty() { &lines } else { "" };
        transport.expect(b"GS\r", format!("{sentences}\r{after}").as_bytes());
        if !writes.is_empty() {
            transport.expect(b"ID\r", b"ID TM-D750\r");
            transport.expect(b"FV\r", b"FV 1.02\r");
            transport.expect(b"TY\r", b"TY K,2,1\r");
        }
        for (index, command) in writes.iter().enumerate() {
            let is_last = index + 1 == writes.len();
            write(&mut transport, command, if is_last { &lines } else { "" });
        }
        for command in undone {
            write(&mut transport, command, "");
        }
        transport.pend_when_empty();
        Radio::new(transport)
    }

    #[tokio::test(start_paused = true)]
    async fn the_output_is_on_only_for_the_reading() -> TestResult {
        let mut radio = radio(
            ["GP 1,0", "GS 1,0,0,0,1,0"],
            &["GP 1,1"],
            &[EARLIER_RMC, PACKET, GGA, RMC],
            &["GP 1,0"],
        );
        let fix = radio.read_position().await?.ok_or("a fix")?;
        assert_eq!(
            fix.to_string(),
            "48.117300, 11.516667, 545.4 m, 8 satellites"
        );
        assert_eq!(fix.speed_knots(), Some(22.4));
        assert_eq!(fix.course_degrees(), Some(84.4));
        assert_eq!(fix.time().to_string(), "12:35:19");
        assert_eq!(fix.date().ok_or("a date")?.to_string(), "1994-03-23");
        assert_eq!(fix.hdop(), Some(0.9));
        let kept = radio.take_output().ok_or("the packet")?;
        assert_eq!(kept.to_string(), PACKET);
        assert_eq!(radio.take_output(), None, "the sentences are of no use now");
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_sentence_is_turned_on_and_off() -> TestResult {
        let mut radio = radio(
            ["GP 1,0", "GS 0,0,0,1,1,0"],
            &["GS 1,0,0,1,1,0", "GP 1,1"],
            &[GGA, RMC],
            &["GP 1,0", "GS 0,0,0,1,1,0"],
        );
        assert!(radio.read_position().await?.is_some(), "a fix");
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn output_that_was_on_stays_on_and_is_kept() -> TestResult {
        let mut radio = radio(["GP 1,1", "GS 1,0,0,0,1,0"], &[], &[GGA, RMC], &[]);
        assert!(radio.read_position().await?.is_some(), "a fix");
        let kept: Vec<String> = std::iter::from_fn(|| radio.take_output())
            .map(|output| output.to_string())
            .collect();
        assert_eq!(kept, [GGA, RMC]);
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn output_that_cannot_be_turned_off_is_an_error() {
        let mut radio = radio(["GP 1,0", "GS 1,0,0,0,1,0"], &["GP 1,1"], &[GGA, RMC], &[]);
        radio.transport.expect(b"GP 1,0\r", b"?\r");
        radio.transport.expect(b"ID\r", b"ID TM-D750\r");
        let read = radio.read_position().await;
        assert!(
            matches!(read, Err(Error::Protocol(ProtocolError::Rejected { .. }))),
            "{read:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiver_without_a_fix_has_no_position() -> TestResult {
        let void = RMC.replace(",A,", ",V,").replace("*6A", "*7D");
        let invalid = GGA.replace(",E,1,", ",E,0,").replace("*47", "*46");
        for lines in [NO_FIX, [invalid.as_str(), RMC], [GGA, void.as_str()]] {
            let mut radio = radio(["GP 1,1", "GS 1,0,0,0,1,0"], &[], &lines, &[]);
            assert_eq!(radio.read_position().await?, None, "{lines:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn one_sentence_is_enough_when_the_time_is_over() -> TestResult {
        for (lines, shown) in [
            (
                [EARLIER_RMC, GGA],
                "48.117300, 11.516667, 545.4 m, 8 satellites",
            ),
            ([EARLIER_RMC, PACKET], "48.117300, 11.516667"),
        ] {
            let mut radio = radio(["GP 1,1", "GS 1,0,0,0,1,0"], &[], &lines, &[]);
            let started = Instant::now();
            let fix = radio.read_position().await?.ok_or("a fix")?;
            assert_eq!(fix.to_string(), shown);
            assert!(started.elapsed() >= POSITION_TIMEOUT, "{lines:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiver_that_is_off_or_silent_is_an_error() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"GP\r", b"GP 0,1\r");
        let off = Radio::new(transport).read_position().await;
        assert!(matches!(off, Err(Error::GpsOff)), "{off:?}");

        let nothing: [&[&str]; 2] = [&[], &[PACKET]];
        for lines in nothing {
            let mut radio = radio(
                ["GP 1,0", "GS 1,0,0,0,1,0"],
                &["GP 1,1"],
                lines,
                &["GP 1,0"],
            );
            let started = Instant::now();
            let silent = radio.read_position().await;
            assert!(
                matches!(
                    silent,
                    Err(Error::NoGpsData {
                        timeout: POSITION_TIMEOUT
                    })
                ),
                "{silent:?}"
            );
            assert!(started.elapsed() < 2 * POSITION_TIMEOUT, "{lines:?}");
            radio.into_transport().assert_complete();
        }
        Ok(())
    }
}
