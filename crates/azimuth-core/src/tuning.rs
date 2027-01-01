//! Reading and changing the frequency of the selected band.

use crate::PendingChange;
use kenwood_thd75::Radio;
use kenwood_thd75::radio::tuning::DirectTuneReceipt;
use kenwood_thd75::recovery::{RecoveryError, RecoveryJournal};
use kenwood_thd75::types::{Band, Frequency};
use kenwood_transport::Transport;
use std::sync::Arc;

use crate::automation::AutomationError;
use crate::early_end::TransferError;

/// A band of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VfoBand {
    /// Band A.
    A,
    /// Band B.
    B,
}

impl From<VfoBand> for Band {
    fn from(value: VfoBand) -> Self {
        match value {
            VfoBand::A => Self::A,
            VfoBand::B => Self::B,
        }
    }
}

impl From<Band> for VfoBand {
    fn from(value: Band) -> Self {
        match value {
            Band::A => Self::A,
            Band::B => Self::B,
        }
    }
}

/// What [`AutomationController::vfo`](crate::AutomationController::vfo) does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum VfoAction {
    /// Read the selected band, its frequency and the battery.
    Read,
    /// Set the frequency of the selected band, which must be in VFO mode.
    ///
    /// Needs a radio of type K01 with TNC and auto information off, manual beacons
    /// and USB audio. [`Radio::direct_tune`] of `kenwood-thd75` lists the ranges,
    /// modes and steps that it takes; anything else is refused before a write.
    Tune {
        /// The band that is selected now. The call does not select it.
        band: VfoBand,
        /// Frequency in MHz, such as `145.245`.
        mhz: String,
    },
    /// Set Band B, in DV mode and with steps of 20 kHz, to a frequency at 223 MHz.
    ///
    /// Needs a USB connection, single band display, and a battery that is charging
    /// or at least two thirds full. Keep a backup of the radio's memory: the call
    /// reads the mode that the radio has stored for this range, changes it to DV
    /// for a moment if it is FM, and puts it back. The radio's USB interface
    /// restarts after each of these steps.
    TuneUsb223 {
        /// `223.000`, `223.020`, `223.040` or `223.060`.
        mhz: String,
    },
    /// Undo the last [`Self::TuneUsb223`] of this session.
    RestoreUsb223,
    /// Undo the last [`Self::Tune`] of this session.
    Restore,
}

/// The frequency after a [`VfoAction`], and counters of the connection.
///
/// The counters begin with the session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VfoReport {
    /// Band that was read or tuned.
    pub band: VfoBand,
    /// Its receive frequency in hertz.
    pub frequency_hz: u32,
    /// Band whose last change can be undone in this session.
    pub restore_band: Option<VfoBand>,
    /// Frequency in hertz that an undo sets.
    pub restore_hz: Option<u32>,
    /// Commands that were answered or failed.
    pub exchanges: u64,
    /// Commands that failed.
    pub errors: u64,
    /// Failed commands that got no answer in time.
    pub timeouts: u64,
    /// Attempts to open the connection again.
    pub reconnects: u64,
    /// Attempts after which the radio answered as before.
    pub restored: u64,
    /// `Empty`, `1/3`, `2/3`, `Full` or `Charging`, for [`VfoAction::Read`] only.
    pub battery: Option<String>,
    /// Messages of the radio that were lost because too many waited.
    pub missed_notifications: u64,
    /// Time of the last command in microseconds.
    pub last_latency_us: Option<u64>,
    /// Time of the slowest command in microseconds.
    pub max_latency_us: Option<u64>,
}

#[derive(Debug)]
pub(crate) enum VfoRequest {
    Read,
    Tune(Band, Frequency),
    TuneUsb223(Frequency),
    RestoreUsb223,
    Restore,
}

impl TryFrom<VfoAction> for VfoRequest {
    type Error = AutomationError;

    fn try_from(value: VfoAction) -> Result<Self, Self::Error> {
        match value {
            VfoAction::Read => Ok(Self::Read),
            VfoAction::Restore => Ok(Self::Restore),
            VfoAction::RestoreUsb223 => Ok(Self::RestoreUsb223),
            VfoAction::TuneUsb223 { mhz } => {
                let frequency = Frequency::from_mhz_str(&mhz).map_err(vfo_error)?;
                if !matches!(
                    frequency.as_hz(),
                    223_000_000 | 223_020_000 | 223_040_000 | 223_060_000
                ) {
                    return Err(vfo_error(
                        "Enter 223.000 through 223.060 MHz on a 20 kHz step.",
                    ));
                }
                Ok(Self::TuneUsb223(frequency))
            }
            VfoAction::Tune { band, mhz } => {
                let frequency = Frequency::from_mhz_str(&mhz).map_err(vfo_error)?;
                Ok(Self::Tune(band.into(), frequency))
            }
        }
    }
}

fn vfo_error(error: impl std::fmt::Display) -> AutomationError {
    AutomationError::VfoOperation {
        detail: error.to_string(),
    }
}

/// The last change of the session, for as long as its recovery file is the
/// same.
#[derive(Default)]
pub(crate) struct VfoState {
    receipt: Option<(DirectTuneReceipt, Arc<PendingChange>)>,
}

impl VfoState {
    pub(crate) async fn execute<T: Transport>(
        &mut self,
        request: VfoRequest,
        radio: &mut Radio<T>,
        journal: &RecoveryJournal,
    ) -> Result<VfoReport, AutomationError> {
        let mut battery = None;
        if self
            .receipt
            .as_ref()
            .is_some_and(|(_, ticket)| ticket.verify(journal).is_err())
        {
            self.receipt = None;
        }
        let (band, frequency) = match request {
            VfoRequest::Read => {
                let band = radio.get_band().await.map_err(vfo_error)?;
                let frequency = radio.get_frequency(band).await.map_err(vfo_error)?;
                battery = Some(
                    radio
                        .get_battery_level()
                        .await
                        .map_err(vfo_error)?
                        .to_string(),
                );
                (band, frequency)
            }
            VfoRequest::Tune(band, target) => {
                let receipt = radio
                    .direct_tune_journaled(band, target, journal)
                    .await
                    .map_err(|error| tuning_error(&error))?;
                self.retain(receipt, journal)?;
                (band, target)
            }
            VfoRequest::TuneUsb223(target) => {
                let receipt = radio
                    .direct_tune_223_journaled(target, journal)
                    .await
                    .map_err(|error| tuning_error(&error))?;
                self.retain(receipt, journal)?;
                (Band::B, target)
            }
            VfoRequest::Restore | VfoRequest::RestoreUsb223 => {
                let (saved, ticket) = self
                    .receipt
                    .as_ref()
                    .ok_or_else(|| vfo_error("No direct frequency change in this connection."))?;
                if ticket.details().pages.contains(&7)
                    != matches!(request, VfoRequest::RestoreUsb223)
                {
                    return Err(vfo_error(
                        "Review the saved tuning operation before restoring.",
                    ));
                }
                let _verified = ticket.restore(radio).await.map_err(|error| match error {
                    AutomationError::EndedEarly { .. } => error,
                    _ => vfo_error(error),
                })?;
                let restored = saved.original().receive_frequency;
                let restored_band = saved.band();
                self.receipt = None;
                (restored_band, restored)
            }
        };
        let health = radio.link_health();
        let micros =
            |duration: std::time::Duration| u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
        Ok(VfoReport {
            band: band.into(),
            frequency_hz: frequency.as_hz(),
            restore_band: self.receipt.as_ref().map(|(saved, _)| saved.band().into()),
            restore_hz: self
                .receipt
                .as_ref()
                .map(|(saved, _)| saved.original().receive_frequency.as_hz()),
            exchanges: health.exchanges,
            errors: health.errors,
            timeouts: health.timeouts,
            reconnects: health.reconnects,
            restored: health.restored,
            battery,
            missed_notifications: health.missed_notifications,
            last_latency_us: health.last_latency.map(micros),
            max_latency_us: health.max_latency.map(micros),
        })
    }

    fn retain(
        &mut self,
        receipt: DirectTuneReceipt,
        journal: &RecoveryJournal,
    ) -> Result<(), AutomationError> {
        if receipt.original().receive_frequency != receipt.target() {
            let ticket = PendingChange::inspect(journal)?.ok_or_else(|| {
                vfo_error("The band was tuned, but its recovery file is missing.")
            })?;
            self.receipt = Some((receipt, ticket));
        }
        Ok(())
    }
}

fn tuning_error(error: &RecoveryError) -> AutomationError {
    error
        .ended_early()
        .unwrap_or_else(|| vfo_error(format_args!("{error}. Read the VFO before another change.")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{EndsAt, Script};
    use kenwood_thd75::WritableMcpPage;
    use kenwood_thd75::protocol::programming::{self, ACK, PAGE_SIZE};
    use kenwood_thd75::radio::programming::McpStop;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The command that tunes Band B to 223.040 MHz.
    const TUNE_223: &[u8] = b"FQ 1,0223040000\r";

    #[test]
    fn only_a_plain_number_is_a_frequency() -> TestResult {
        let request = |mhz: &str| {
            VfoRequest::try_from(VfoAction::Tune {
                band: VfoBand::B,
                mhz: mhz.to_owned(),
            })
        };
        for text in ["", "14.52e1", "145.2400007", "145.24 MHz", "-20", "NaN"] {
            assert!(request(text).is_err(), "invalid MHz accepted: {text}");
        }
        let VfoRequest::Tune(band, target) = request("145.245")? else {
            return Err("no tune request".into());
        };
        assert_eq!(band, Band::B);
        assert_eq!(target.as_hz(), 145_245_000);
        for mhz in ["223.000", "223.020", "223.040", "223.060"] {
            assert!(matches!(
                VfoRequest::try_from(VfoAction::TuneUsb223 {
                    mhz: mhz.to_owned()
                })?,
                VfoRequest::TuneUsb223(_)
            ));
        }
        for mhz in ["223.010", "223.080", "145.245"] {
            assert!(
                VfoRequest::try_from(VfoAction::TuneUsb223 {
                    mhz: mhz.to_owned()
                })
                .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn reading_and_a_restore_without_a_change_write_nothing() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"BL\r", b"BL 4\r");
        let mut radio = Radio::new(Script(&mut mock));
        let mut state = VfoState::default();
        let journal = crate::changes::test_journal();
        let report = state
            .execute(VfoRequest::Read, &mut radio, &journal)
            .await?;
        assert_eq!(report.band, VfoBand::B);
        assert_eq!(report.frequency_hz, 145_240_000);
        assert_eq!(report.exchanges, 3);
        assert_eq!(report.battery.as_deref(), Some("Charging"));
        assert_eq!(report.missed_notifications, 0);
        assert!(report.last_latency_us.is_some());
        assert!(report.max_latency_us >= report.last_latency_us);
        assert_eq!(report.restore_hz, None);
        let restore = state
            .execute(VfoRequest::Restore, &mut radio, &journal)
            .await;
        assert!(
            matches!(restore, Err(AutomationError::VfoOperation { .. })),
            "{restore:?}"
        );
        assert_eq!(radio.link_health().exchanges, 3);
        radio.disconnect().await?;
        mock.assert_complete();
        Ok(())
    }

    /// Expect the questions about all settings of Band B: at 223 MHz it is in DV
    /// with 20 kHz steps, else in FM with 5 kHz steps.
    fn expect_snapshot(mock: &mut MockTransport, hz: u32) {
        let (mode, step, shift) = if hz < 223_000_000 {
            (0, 0, 2)
        } else {
            (1, 7, 0)
        };
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"PT\r", b"PT 0\r");
        mock.expect(b"AI\r", b"AI 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"DL\r", b"DL 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"VM 0\r", b"VM 0,3\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"MD 1\r", format!("MD 1,{mode}\r").into_bytes());
        mock.expect(b"SF 1\r", format!("SF 1,{step}\r").into_bytes());
        mock.expect(b"FT\r", b"FT 0\r");
        mock.expect(b"FQ 1\r", format!("FQ 1,{hz:010}\r").into_bytes());
        let channel = format!(
            "FO 1,{hz:010},0003000000,{step},{step},{mode},0,0,0,0,0,0,0,{shift},08,08,000,0,CQCQCQ,0,00\r"
        );
        mock.expect(b"FO 1\r", channel.into_bytes());
    }

    /// Expect what comes before each use of page 7, which has the saved mode.
    fn expect_questions_223(mock: &mut MockTransport, hz: u32) {
        expect_snapshot(mock, hz);
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(b"BL\r", b"BL 3\r");
    }

    /// Expect programming mode with page 7. It has FM, or it has DV and gets FM.
    fn expect_mode_page(mock: &mut MockTransport, gets_fm: bool) -> TestResult {
        let page = WritableMcpPage::new(7)?;
        let with_mode = |mode| {
            let mut bytes = [0; PAGE_SIZE];
            bytes[0x38..=0x39].copy_from_slice(&[7, mode]);
            programming::build_write_command(page, &bytes)
        };
        let read = |mock: &mut MockTransport, mode| {
            mock.expect(
                &programming::build_read_command(page.page()),
                with_mode(mode),
            );
            mock.expect(&[ACK], &[ACK]);
        };
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        if gets_fm {
            read(mock, 1);
            mock.expect(with_mode(0), &[ACK]);
        }
        read(mock, 0);
        mock.expect(&[programming::EXIT], &[ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        Ok(())
    }

    /// Expect a change from 223.020 to 223.040 MHz until the saved mode, which is
    /// FM, has to be written again.
    fn expect_tune_223(mock: &mut MockTransport) -> TestResult {
        expect_questions_223(mock, 223_020_000);
        expect_mode_page(mock, false)?;
        expect_snapshot(mock, 223_020_000);
        mock.expect(b"MD 1,1\r", b"MD 1,1\r");
        expect_snapshot(mock, 223_020_000);
        mock.expect(TUNE_223, TUNE_223);
        expect_snapshot(mock, 223_040_000);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_tune_at_223_mhz_that_ends_early_tells_whether_it_changed_the_mode() -> TestResult {
        for (command, changed_pages) in [(&b"BL\r"[..], vec![]), (TUNE_223, vec![7])] {
            let is_changed = !changed_pages.is_empty();
            let mut mock = MockTransport::new();
            if is_changed {
                expect_tune_223(&mut mock)?;
            } else {
                expect_questions_223(&mut mock, 223_020_000);
            }
            let journal = crate::changes::test_journal();

            let result = VfoState::default()
                .execute(
                    VfoRequest::TuneUsb223(Frequency::new(223_040_000)),
                    &mut EndsAt::radio(Script(&mut mock), command),
                    &journal,
                )
                .await;

            assert_eq!(
                result.err(),
                Some(AutomationError::EndedEarly { changed_pages })
            );
            let saved = PendingChange::inspect(&journal)?;
            assert_eq!(saved.is_some(), is_changed, "it can be restored");
            mock.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_restoration_at_223_mhz_that_ends_early_can_be_repeated() -> TestResult {
        let mut mock = MockTransport::new();
        expect_tune_223(&mut mock)?;
        expect_mode_page(&mut mock, true)?;
        expect_snapshot(&mut mock, 223_040_000);
        expect_questions_223(&mut mock, 223_040_000);
        let mut radio = Radio::new(Script(&mut mock));
        let mut state = VfoState::default();
        let journal = crate::changes::test_journal();
        let tune = VfoRequest::TuneUsb223(Frequency::new(223_040_000));
        let _tuned = state.execute(tune, &mut radio, &journal).await?;
        let no_time = McpStop::default();
        no_time.request();
        radio.set_mcp_stop(no_time);

        let result = state
            .execute(VfoRequest::RestoreUsb223, &mut radio, &journal)
            .await;

        let nothing_changed = AutomationError::EndedEarly {
            changed_pages: Vec::new(),
        };
        assert_eq!(result.err(), Some(nothing_changed));
        assert!(PendingChange::inspect(&journal)?.is_some());
        radio.disconnect().await?;
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn after_a_restart_a_restore_by_hand_is_noticed() -> TestResult {
        let mut mock = MockTransport::new();
        expect_snapshot(&mut mock, 145_240_000);
        mock.expect(b"FQ 1,0145245000\r", b"FQ 1,0145245000\r");
        expect_snapshot(&mut mock, 145_245_000);
        let mut radio = Radio::new(Script(&mut mock));
        let journal = crate::changes::test_journal();
        let tune = VfoRequest::Tune(Band::B, Frequency::new(145_245_000));
        let _tuned = VfoState::default()
            .execute(tune, &mut radio, &journal)
            .await?;
        radio.disconnect().await?;
        mock.assert_complete();
        let saved = RecoveryJournal::new(journal.path());
        let review = PendingChange::inspect(&saved)?.ok_or("missing journal")?;
        let details = review.details();
        assert_eq!(details.kind, crate::ChangeKind::Tuning);
        assert_eq!(details.original_hz, Some(145_240_000));
        assert_eq!(details.target_hz, Some(145_245_000));
        let mut after_restart = MockTransport::new();
        expect_snapshot(&mut after_restart, 145_240_000);
        let mut reopened = Radio::new(Script(&mut after_restart));
        assert_eq!(
            review.restore(&mut reopened).await?,
            crate::ChangeResult::Unchanged
        );
        assert!(review.restore(&mut reopened).await.is_err());
        assert!(review.discard().is_err());
        reopened.disconnect().await?;
        after_restart.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn one_change_blocks_the_next_until_it_is_restored() -> TestResult {
        let mut mock = MockTransport::new();
        expect_snapshot(&mut mock, 145_240_000);
        mock.expect(b"FQ 1,0145245000\r", b"FQ 1,0145245000\r");
        expect_snapshot(&mut mock, 145_245_000);
        expect_snapshot(&mut mock, 145_250_000);
        expect_snapshot(&mut mock, 145_245_000);
        mock.expect(b"FQ 1,0145240000\r", b"FQ 1,0145240000\r");
        expect_snapshot(&mut mock, 145_240_000);

        let mut radio = Radio::new(Script(&mut mock));
        let mut state = VfoState::default();
        let journal = crate::changes::test_journal();
        let tune = || VfoRequest::Tune(Band::B, Frequency::new(145_245_000));
        let report = state.execute(tune(), &mut radio, &journal).await?;
        assert_eq!(report.frequency_hz, 145_245_000);
        assert_eq!(report.restore_band, Some(VfoBand::B));
        assert_eq!(report.restore_hz, Some(145_240_000));
        assert!(state.execute(tune(), &mut radio, &journal).await.is_err());
        let refusal = state
            .execute(VfoRequest::Restore, &mut radio, &journal)
            .await;
        assert!(
            matches!(refusal, Err(AutomationError::VfoOperation { .. })),
            "{refusal:?}"
        );
        let restored = state
            .execute(VfoRequest::Restore, &mut radio, &journal)
            .await?;
        assert!(journal.inspect()?.is_none());
        assert_eq!(restored.frequency_hz, 145_240_000);
        assert_eq!(restored.restore_hz, None);
        assert_eq!(restored.restore_band, None);
        radio.disconnect().await?;
        mock.assert_complete();
        Ok(())
    }
}
