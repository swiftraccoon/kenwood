//! Selected-band CAT tuning and in-session restoration.

use crate::PendingChange;
use kenwood_thd75::Radio;
use kenwood_thd75::radio::tuning::DirectTuneReceipt;
use kenwood_thd75::recovery::{RecoveryError, RecoveryJournal};
use kenwood_thd75::types::{Band, Frequency};
use kenwood_transport::Transport;
use std::sync::Arc;

use crate::automation::AutomationError;

/// Band named in a VFO request or observed on the radio.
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

/// Operation on the qualified controller's selected band.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum VfoAction {
    /// Read the selected band, frequency and battery state without a tuning write.
    Read,
    /// Request a short frequency write with complete before and after checks.
    Tune {
        /// Already selected band. The driver never selects a band for this operation.
        band: VfoBand,
        /// Decimal MHz, validated by [`Frequency::from_mhz_str`] before queueing.
        mhz: String,
    },
    /// Tune the selected Band B DV VFO over USB, permitting the guarded
    /// saved-mode page check and conditional restoration.
    TuneUsb223 {
        /// Decimal MHz, 223.000 through 223.060 on a 20 kHz grid.
        mhz: String,
    },
    /// Restore the last verified USB 223 MHz change, including its mode page.
    RestoreUsb223,
    /// Verify the last changed VFO and restore its prior frequency.
    Restore,
}

/// Result of an explicit VFO operation, including a snapshot of CAT counters.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VfoReport {
    /// Band read or verified by the operation.
    pub band: VfoBand,
    /// Reported receive frequency in hertz.
    pub frequency_hz: u32,
    /// Band with a retained restore point, if any.
    pub restore_band: Option<VfoBand>,
    /// Previous frequency in hertz, present exactly when `restore_band` is present.
    pub restore_hz: Option<u32>,
    /// Completed typed CAT exchanges, including rejected commands and errors.
    pub exchanges: u64,
    /// CAT exchanges that returned an error.
    pub errors: u64,
    /// Timeouts included in the CAT error count.
    pub timeouts: u64,
    /// Reconnect attempts since the controller opened.
    pub reconnects: u64,
    /// Reconnects that restored the retained CAT state.
    pub restored: u64,
    /// Battery level returned by BL during a read. Changes omit this query.
    pub battery: Option<String>,
    /// Notifications lost to monitor queue overflow since connection.
    pub missed_notifications: u64,
    /// Last completed typed CAT exchange in microseconds.
    pub last_latency_us: Option<u64>,
    /// Slowest completed typed CAT exchange in microseconds.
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

/// Retain the verified in-session receipt only while its journal is current.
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
                let _verified = ticket.restore(radio).await.map_err(vfo_error)?;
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
            let ticket = PendingChange::inspect(journal)?
                .ok_or_else(|| vfo_error("No recovery file for the verified tune."))?;
            self.receipt = Some((receipt, ticket));
        }
        Ok(())
    }
}

fn tuning_error(error: &RecoveryError) -> AutomationError {
    vfo_error(format_args!("{error}. Read the VFO before another change."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::{MockTransport, TransportError};

    #[test]
    fn tuning_candidates_validate_exact_decimal_mhz() -> Result<(), Box<dyn std::error::Error>> {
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
            return Err("missing typed tune request".into());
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
    async fn read_and_missing_restore_point_are_write_free()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
        mock.expect(b"BL\r", b"BL 4\r");
        let mut radio = Radio::new(Usb(mock));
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
        Ok(())
    }

    struct Usb(MockTransport);

    impl Transport for Usb {
        fn uses_usb_serial(&self) -> bool {
            true
        }

        async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
            self.0.write(bytes).await
        }

        async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
            self.0.read(buffer).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.0.assert_complete();
            self.0.close().await
        }
    }

    fn expect_snapshot(mock: &mut MockTransport, hz: u32) {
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
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"FT\r", b"FT 0\r");
        mock.expect(b"FQ 1\r", format!("FQ 1,{hz:010}\r").into_bytes());
        mock.expect(
            b"FO 1\r",
            format!("FO 1,{hz:010},0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r")
                .into_bytes(),
        );
    }

    #[tokio::test]
    async fn reopened_journal_recognizes_manual_restore_and_rejects_old_review()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        expect_snapshot(&mut mock, 145_240_000);
        mock.expect(b"FQ 1,0145245000\r", b"FQ 1,0145245000\r");
        expect_snapshot(&mut mock, 145_245_000);
        let mut radio = Radio::new(Usb(mock));
        let journal = crate::changes::test_journal();
        let tune = VfoRequest::Tune(Band::B, Frequency::new(145_245_000));
        let _tuned = VfoState::default()
            .execute(tune, &mut radio, &journal)
            .await?;
        radio.disconnect().await?;
        let saved = RecoveryJournal::new(journal.path());
        let review = PendingChange::inspect(&saved)?.ok_or("missing journal")?;
        let details = review.details();
        assert_eq!(details.kind, crate::ChangeKind::Tuning);
        assert_eq!(details.original_hz, Some(145_240_000));
        assert_eq!(details.target_hz, Some(145_245_000));
        let mut after_restart = MockTransport::new();
        expect_snapshot(&mut after_restart, 145_240_000);
        let mut reopened = Radio::new(Usb(after_restart));
        assert_eq!(
            review.restore(&mut reopened).await?,
            crate::ChangeResult::Unchanged
        );
        assert!(review.restore(&mut reopened).await.is_err());
        assert!(review.discard().is_err());
        reopened.disconnect().await?;
        Ok(())
    }

    #[tokio::test]
    async fn pending_tune_blocks_replacement_and_survives_stale_readback()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        expect_snapshot(&mut mock, 145_240_000);
        mock.expect(b"FQ 1,0145245000\r", b"FQ 1,0145245000\r");
        expect_snapshot(&mut mock, 145_245_000);
        expect_snapshot(&mut mock, 145_250_000);
        expect_snapshot(&mut mock, 145_245_000);
        mock.expect(b"FQ 1,0145240000\r", b"FQ 1,0145240000\r");
        expect_snapshot(&mut mock, 145_240_000);

        let mut radio = Radio::new(Usb(mock));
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
        Ok(())
    }
}
