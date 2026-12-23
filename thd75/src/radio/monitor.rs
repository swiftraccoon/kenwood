//! Follows what the radio reports by itself, without asking again and again.
//!
//! ```no_run
//! use kenwood_thd75::{Error, MonitorEvent, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn listen(radio: &mut Radio<impl Transport>) -> Result<(), Error> {
//!     let mut monitor = radio.monitor();
//!     monitor.enable_auto_info().await?;
//!     loop {
//!         match monitor.next_event().await? {
//!             MonitorEvent::Notification { response, .. } => println!("{response:?}"),
//!             MonitorEvent::Lagged { missed } => eprintln!("missed {missed} reports"),
//!             _ => {}
//!         }
//!         monitor.sample_pending().await?;
//!     }
//! }
//! ```
//!
//! Before this, call [`Radio::get_serial_information`] once, and note what
//! [`Radio::get_auto_info`] returns. If it was `false`, call
//! [`Radio::disable_auto_info_after_monitor`] at the end.
//!
//! A monitor borrows the radio. To send other commands in between, use
//! [`CatMonitor::pause`] and [`Radio::resume_monitor`].
//!
//! GPS sentences that arrive update [`CatMonitor::live_gps_fix`]. They are not
//! events and do not end [`CatMonitor::next_event`], so show a position with a
//! timer.

use std::collections::HashSet;

use kenwood_transport::Transport;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

use super::{CatState, LinkState, McpPhase, Radio};
use crate::protocol::{self, Response};
use crate::types::Band;
use crate::{BandState, Error, StateChange, StateMonitor};

/// What [`CatMonitor::next_event`] returns.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum MonitorEvent {
    /// The radio reported a value, or [`CatMonitor::sample_pending`] read the
    /// S-meter.
    Notification {
        /// The value.
        response: Response,
        /// What this changed in [`CatMonitor::band`], if anything.
        change: Option<StateChange>,
    },
    /// Reports were lost, because more than 64 waited. Nothing is known about the
    /// bands any more.
    Lagged {
        /// How many were lost.
        missed: u64,
    },
}

/// Receives the reports of a radio, which it borrows.
///
/// [`Radio::monitor`] creates it. Creating and dropping it sends nothing:
/// whether the radio reports is a setting of the radio.
#[derive(Debug)]
pub struct CatMonitor<'a, T: Transport> {
    radio: &'a mut Radio<T>,
    subscription: MonitorSubscription,
}

/// A paused [`CatMonitor`], with the reports not yet read.
///
/// Reports that arrive during other commands are added to them. Continue with
/// [`Radio::resume_monitor`].
#[derive(Debug)]
pub struct MonitorSubscription {
    notifications: Receiver<Response>,
    state: StateMonitor,
    pending: HashSet<Band>,
    reconnects: u64,
}

impl MonitorSubscription {
    /// Returns how many reports wait, with those that will count as missed.
    ///
    /// After a command, this many of the next events are older than its reply. A
    /// [`MonitorEvent::Lagged`] counts for the number that it names.
    #[must_use]
    pub fn queued_notifications(&self) -> usize {
        self.notifications.len()
    }

    /// Returns what was known about a band at the pause.
    #[must_use]
    pub const fn band(&self, band: Band) -> &BandState {
        self.state.band(band)
    }
}

impl<T: Transport> Radio<T> {
    /// Borrows the radio to receive what it reports by itself.
    ///
    /// This sends nothing. Nothing is known about the bands before the first
    /// reports.
    pub fn monitor(&mut self) -> CatMonitor<'_, T> {
        CatMonitor {
            subscription: MonitorSubscription {
                notifications: self.subscribe(),
                state: StateMonitor::new(),
                pending: HashSet::new(),
                reconnects: self.health.reconnects,
            },
            radio: self,
        }
    }

    /// Continues a monitor after a [pause](CatMonitor::pause).
    ///
    /// After a reconnect, or if the monitor belongs to another radio, this starts a
    /// new one. Drop a paused monitor before a KISS or MMDVM session.
    pub fn resume_monitor(&mut self, subscription: MonitorSubscription) -> CatMonitor<'_, T> {
        if subscription.reconnects != self.health.reconnects
            || !subscription.notifications.same_channel(&self.subscribe())
        {
            return self.monitor();
        }
        CatMonitor {
            radio: self,
            subscription,
        }
    }

    /// Switches the reports of the radio off (`AI 0`).
    ///
    /// Call this at the end of a monitor if [`get_auto_info`](Self::get_auto_info)
    /// was `false` before it. If a report arrived only in part, or a command has
    /// failed, this first opens the connection again and checks the model and the
    /// serial number.
    ///
    /// # Errors
    ///
    /// - [`Error::RecoveryIdentityRequired`]: the connection must be opened again,
    ///   but [`get_serial_information`](Self::get_serial_information) was never
    ///   called.
    /// - [`Error::RadioIdentityMismatch`]: another radio answered.
    /// - The [errors of a CAT command](Self#errors-of-a-cat-command).
    ///
    /// After an error the radio may still report.
    pub async fn disable_auto_info_after_monitor(&mut self) -> Result<(), Error> {
        if self.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        self.require_unpoisoned_gm_stream()?;
        if self.cat_state == CatState::Ready
            && !self.desynced
            && let Err(error) = self.finish_idle_frames().await
        {
            tracing::debug!(%error, "idle frame incomplete at monitor shutdown");
        }
        let recovering = self.cat_state == CatState::RecoveryRequired;
        if recovering {
            if self.serial_information.is_none() {
                return Err(Error::RecoveryIdentityRequired);
            }
            self.reopen_and_identify().await?;
        }
        self.set_auto_info(false).await?;
        if recovering {
            self.health.restored = self.health.restored.saturating_add(1);
        }
        Ok(())
    }

    /// Reads the rest of a line that has begun, so that it cannot be taken for the
    /// reply to the next command.
    pub(super) async fn finish_idle_frames(&mut self) -> Result<(), Error> {
        if self.codec.is_empty() {
            return Ok(());
        }
        let timeout = self.timeout;
        let drain = async {
            loop {
                while self.publish_buffered() {}
                if self.codec.is_empty() {
                    return Ok(());
                }
                self.read_idle_chunk().await?;
            }
        };
        tokio::time::timeout(timeout, drain).await.map_err(|_| {
            self.fail_idle_read();
            Error::Timeout(timeout)
        })?
    }

    fn publish_buffered(&mut self) -> bool {
        while let Some(frame) = self.codec.next_frame() {
            if self.live_gps.consume(&frame) {
                continue;
            }
            match protocol::parse(&frame) {
                Ok(response) => {
                    drop(self.notifications.send(response));
                    return true;
                }
                Err(error) => tracing::debug!(%error, "discarding unparseable idle frame"),
            }
        }
        false
    }

    async fn read_idle_chunk(&mut self) -> Result<(), Error> {
        if let Err(error) = self.read_cat_chunk().await {
            self.fail_idle_read();
            return Err(error);
        }
        // Lets other tasks run even if every read returns at once.
        tokio::task::yield_now().await;
        Ok(())
    }

    fn fail_idle_read(&mut self) {
        self.cat_state = CatState::RecoveryRequired;
        let _previous = self.link_state_tx.send_replace(LinkState::Down);
    }
}

impl<T: Transport> CatMonitor<'_, T> {
    /// Returns the position of the radio, see [`Radio::live_gps_fix`].
    ///
    /// [`next_event`](Self::next_event) reads the sentences for it.
    #[must_use]
    pub fn live_gps_fix(&self) -> Option<super::live_gps::LiveGpsFix> {
        self.radio.live_gps_fix()
    }

    /// Releases the radio for other commands. The radio goes on reporting.
    #[must_use]
    pub fn pause(self) -> MonitorSubscription {
        self.subscription
    }

    /// Returns what the reports so far say about a band.
    #[must_use]
    pub const fn band(&self, band: Band) -> &BandState {
        self.subscription.band(band)
    }

    /// Switches the reports of the radio on, see [`Radio::set_auto_info`].
    ///
    /// Reports that arrive before the reply are kept.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Radio::set_auto_info`]. The reports may be on
    /// nevertheless.
    pub async fn enable_auto_info(&mut self) -> Result<(), Error> {
        self.radio.set_auto_info(true).await
    }

    /// Waits for the next report of the radio, without sending anything.
    ///
    /// There is no time limit. If this future is dropped, no report is lost, so it
    /// can stand in `tokio::select!`. Lines that cannot be read are left out.
    /// Receivers of [`Radio::subscribe`] get the same reports.
    ///
    /// # Errors
    ///
    /// - [`Error::Transport`]: the connection failed or was closed.
    /// - [`Error::Protocol`]: a line was too long.
    /// - [`Error::CatRecoveryRequired`], [`Error::MemoryReadStreamPoisoned`] or
    ///   [`Error::McpInterrupted`]: an earlier exchange was not completed.
    ///
    /// [`Radio::recover_cat`] repairs all of them.
    pub async fn next_event(&mut self) -> Result<MonitorEvent, Error> {
        if self.radio.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        self.radio.require_cat_ready()?;
        loop {
            match self.subscription.notifications.try_recv() {
                Ok(response) => {
                    let change = self.subscription.state.apply(&response);
                    match change {
                        Some(StateChange::BecameBusy { band }) => {
                            let _new = self.subscription.pending.insert(band);
                        }
                        Some(StateChange::BecameIdle { band } | StateChange::SMeter { band }) => {
                            let _removed = self.subscription.pending.remove(&band);
                        }
                        _ => {}
                    }
                    return Ok(MonitorEvent::Notification { response, change });
                }
                Err(TryRecvError::Lagged(missed)) => {
                    self.radio.health.record_lag(missed);
                    self.subscription.state = StateMonitor::new();
                    self.subscription.pending.clear();
                    return Ok(MonitorEvent::Lagged { missed });
                }
                Err(TryRecvError::Closed) => unreachable!("the borrowed radio owns the sender"),
                Err(TryRecvError::Empty) => {}
            }
            if !self.radio.publish_buffered() {
                self.radio.read_idle_chunk().await?;
            }
        }
    }

    /// Reads the S-meter once if the squelch of a band has opened.
    ///
    /// Call this after each event. It does nothing if the squelch is closed again,
    /// if the radio reported the meter itself, or while other reports wait. The
    /// value arrives with [`next_event`](Self::next_event). Reading it more often
    /// makes the radio report signals on Band B that are not there.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Radio#errors-of-a-cat-command).
    pub async fn sample_pending(&mut self) -> Result<(), Error> {
        if self.subscription.pending.is_empty()
            || !self.subscription.notifications.is_empty()
            || self.radio.publish_buffered()
            || !self.radio.codec.is_empty()
        {
            return Ok(());
        }
        if let Some(band) = Band::ALL
            .into_iter()
            .find(|band| self.subscription.pending.remove(band))
        {
            let level = self.radio.get_smeter(band).await?;
            drop(
                self.radio
                    .notifications
                    .send(Response::Smeter { band, level }),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kenwood_transport::MockTransport;

    use super::*;
    use crate::error::ProtocolError;
    use crate::protocol::Codec;
    use crate::types::SMeterReading;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test(start_paused = true)]
    async fn shutdown_reopens_on_a_truncated_push_without_replaying_streaming() -> TestResult {
        for same_radio in [true, false] {
            let mut mock = MockTransport::new();
            mock.expect(b"AE\r", b"AE SYN00001,K01\r");
            mock.expect(b"AI 1\r", b"AI 1\rBY 1,");
            mock.pend_when_empty();
            mock.expect_reopen(Ok(()));
            mock.expect(b"ID\r", b"ID TH-D75\r");
            if same_radio {
                mock.expect(b"AE\r", b"AE SYN00001,K01\r");
                mock.expect(b"AI 0\r", b"AI 0\r");
            } else {
                mock.expect(b"AE\r", b"AE SYN00002,K01\r");
            }
            let mut radio = Radio::new(mock);
            let _identity = radio.get_serial_information().await?;
            radio.monitor().enable_auto_info().await?;
            let result = radio.disable_auto_info_after_monitor().await;
            if same_radio {
                result?;
                assert!(
                    !radio.auto_info_enabled,
                    "temporary setting must be cleared"
                );
                assert_eq!(radio.link_health().restored, 1);
            } else {
                assert!(
                    matches!(result, Err(Error::RadioIdentityMismatch { .. })),
                    "{result:?}"
                );
                assert!(
                    radio.cat_recovery_required(),
                    "unverified link must stay blocked"
                );
                assert_eq!(radio.link_health().restored, 0);
            }
            radio.transport.assert_complete();
            radio.transport.assert_reopen_script_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_requires_prior_identity_after_link_loss() {
        let mut mock = MockTransport::new();
        mock.queue_read(b"");
        let mut radio = Radio::new(mock);
        let event = radio.monitor().next_event().await;
        assert!(event.is_err(), "{event:?}");
        let result = radio.disable_auto_info_after_monitor().await;
        assert!(
            matches!(result, Err(Error::RecoveryIdentityRequired)),
            "{result:?}"
        );
        assert!(
            radio.transport.writes().is_empty(),
            "no identity for recovery"
        );
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
    }

    #[tokio::test(start_paused = true)]
    async fn pause_retains_updates_and_pending_samples_across_commands() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 1,1\r");
        mock.expect(b"ID\r", b"BY 0,0\rID TH-D75\r");
        mock.expect(b"SM 1\r", b"SM 1,0003\r");
        let mut radio = Radio::new(mock);
        let mut monitor = radio.monitor();
        let _opening = monitor.next_event().await?;
        let paused = monitor.pause();
        assert_eq!(paused.band(Band::B).busy, Some(true));
        assert_eq!(paused.queued_notifications(), 0);
        let _model = radio.identify().await?;
        assert_eq!(paused.queued_notifications(), 1);
        let mut monitor = radio.resume_monitor(paused);
        monitor.sample_pending().await?;
        let _close = monitor.next_event().await?;
        assert_eq!(monitor.band(Band::A).busy, Some(false));
        monitor.sample_pending().await?;
        let _sample = monitor.next_event().await?;
        assert_eq!(monitor.band(Band::B).s_meter, Some(SMeterReading::new(3)?));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn pause_discards_observations_on_other_radios_and_reconnects() -> TestResult {
        for same_radio in [false, true] {
            let mut mock = MockTransport::new();
            mock.queue_read(b"BY 1,1\r");
            if same_radio {
                mock.expect_reopen(Ok(()));
                mock.expect(b"ID\r", b"ID TH-D75\r");
            }
            let mut first = Radio::new(mock);
            let mut other = Radio::new(MockTransport::new());
            let mut monitor = first.monitor();
            let _opening = monitor.next_event().await?;
            let paused = monitor.pause();
            let radio = if same_radio {
                first.reconnect().await?;
                &mut first
            } else {
                &mut other
            };
            let mut resumed = radio.resume_monitor(paused);
            assert_eq!(resumed.band(Band::B), &BandState::default());
            resumed.sample_pending().await?;
            first.transport.assert_complete();
            other.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn handoff_routes_buffered_and_partial_frequency_before_command() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 1,1\rFQ 0,0145000000\rFQ 0,0146");
        mock.queue_read_delayed(b"000000\r", Duration::from_millis(20));
        mock.expect(b"FQ 0\r", b"FQ 0,0147000000\r");
        let mut radio = Radio::new(mock);
        let _event = radio.monitor().next_event().await?;
        let mut observer = radio.subscribe();
        let frequency = radio.get_frequency(Band::A).await?;
        assert_eq!(
            frequency.as_hz(),
            147_000_000,
            "a buffered push cannot answer a new command"
        );
        for expected in [145_000_000, 146_000_000] {
            let response = observer.try_recv()?;
            assert!(
                matches!(response, Response::Frequency { band: Band::A, frequency } if frequency.as_hz() == expected),
                "missing routed push: {response:?}"
            );
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn handoff_times_out_without_writing_over_an_incomplete_frame() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 1,1\rFQ 0,");
        mock.pend_when_empty();
        let mut radio = Radio::new(mock);
        let _event = radio.monitor().next_event().await?;
        let start = tokio::time::Instant::now();
        let result = radio.identify().await;
        assert!(matches!(result, Err(Error::Timeout(_))), "{result:?}");
        assert_eq!(start.elapsed(), radio.timeout);
        assert!(
            radio.transport.writes().is_empty(),
            "an incomplete idle frame blocked dispatch"
        );
        assert!(
            radio.cat_recovery_required(),
            "CAT cannot resume on an incomplete frame"
        );
        assert_eq!(radio.link_health().exchanges, 0);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn idle_read_survives_cancel_and_returns_the_radio_for_commands() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 1,");
        mock.queue_read_delayed(b"1\r", Duration::from_millis(20));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let mut observer = radio.subscribe();
        let mut monitor = radio.monitor();
        let first = tokio::time::timeout(Duration::from_millis(10), monitor.next_event()).await;
        assert!(
            first.is_err(),
            "partial frame must remain pending: {first:?}"
        );
        let event = monitor.next_event().await?;
        assert!(
            matches!(
                event,
                MonitorEvent::Notification {
                    change: Some(StateChange::BecameBusy { band: Band::B }),
                    ..
                }
            ),
            "the cancelled read must preserve the prefix: {event:?}"
        );
        let update = observer.try_recv()?;
        assert!(
            matches!(
                update,
                Response::Busy {
                    band: Band::B,
                    busy: true
                }
            ),
            "subscriber missed the idle update: {update:?}"
        );
        drop(monitor);
        let _info = radio.identify().await?;
        assert_eq!(radio.transport.writes().len(), 1);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn meter_sample_follows_interleaved_close_and_stays_zero() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"AI 1\r", b"BY 1,1\rAI 1\rBY 1,1\r");
        mock.expect(b"SM 1\r", b"BY 1,0\rSM 1,0004\r");
        let mut radio = Radio::new(mock);
        let mut monitor = radio.monitor();
        monitor.enable_auto_info().await?;
        for busy in [true, true, false, false] {
            let _event = monitor.next_event().await?;
            assert_eq!(monitor.band(Band::B).busy, Some(busy));
            monitor.sample_pending().await?;
        }
        assert_eq!(monitor.band(Band::B).s_meter, Some(SMeterReading::ZERO));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn queued_close_and_pushed_meter_cancel_pending_queries() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 1,1\rBY 0,1\rBY 1,0\rSM 0,0003\r");
        let mut radio = Radio::new(mock);
        let mut monitor = radio.monitor();
        for _ in 0..4 {
            let _event = monitor.next_event().await?;
            monitor.sample_pending().await?;
        }
        assert_eq!(monitor.band(Band::B).s_meter, Some(SMeterReading::ZERO));
        assert_eq!(monitor.band(Band::A).s_meter, Some(SMeterReading::new(3)?));
        assert!(
            radio.transport.writes().is_empty(),
            "a buffered update superseded both reads"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn gap_invalidates_both_bands_and_cancels_meter_requests() -> TestResult {
        let mut mock = MockTransport::new();
        mock.queue_read(b"BY 0,1\rBY 1,0\r");
        let mut burst = b"BY 1,0\r".repeat(65);
        burst.extend_from_slice(b"AI 1\r");
        mock.expect(b"AI 1\r", burst);
        let mut radio = Radio::new(mock);
        let mut monitor = radio.monitor();
        let _opened = monitor.next_event().await?;
        let _closed = monitor.next_event().await?;
        assert_eq!(monitor.band(Band::A).busy, Some(true));
        assert_eq!(monitor.band(Band::B).busy, Some(false));
        monitor.enable_auto_info().await?;
        let paused = monitor.pause();
        assert_eq!(paused.queued_notifications(), 65);
        let mut monitor = radio.resume_monitor(paused);
        let gap = monitor.next_event().await?;
        assert!(matches!(gap, MonitorEvent::Lagged { missed: 1 }), "{gap:?}");
        for band in Band::ALL {
            assert_eq!(monitor.band(band), &BandState::default());
        }
        for _ in 0..64 {
            let _event = monitor.next_event().await?;
            monitor.sample_pending().await?;
        }
        assert_eq!(monitor.band(Band::B).busy, Some(false));
        assert_eq!(monitor.band(Band::A).busy, None);
        assert_eq!(radio.link_health().missed_notifications, 1);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn idle_eof_and_overflow_require_recovery() {
        for overflow in [false, true] {
            let mut mock = MockTransport::new();
            if overflow {
                mock.queue_read(vec![b'A'; Codec::MAX_BUFFERED_BYTES + 1]);
            } else {
                mock.queue_read(b"");
            }
            let mut radio = Radio::new(mock);
            let result = radio.monitor().next_event().await;
            assert!(
                matches!(
                    (&result, overflow),
                    (
                        Err(Error::Protocol(ProtocolError::FrameTooLong { .. })),
                        true
                    ) | (Err(Error::Transport(_)), false)
                ),
                "idle failure must be reported: {result:?}"
            );
            assert_eq!(*radio.link_state().borrow(), LinkState::Down);
            let next = radio.monitor().next_event().await;
            assert!(matches!(next, Err(Error::CatRecoveryRequired)), "{next:?}");
            let command = radio.identify().await;
            assert!(
                matches!(command, Err(Error::CatRecoveryRequired)),
                "{command:?}"
            );
            radio.transport.assert_complete();
        }
    }
}
