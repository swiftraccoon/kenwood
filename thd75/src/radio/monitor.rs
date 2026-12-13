//! Idle CAT reception on a borrowed radio.
//!
//! [`Radio::monitor`] subscribes without sending any commands. Drive
//! [`CatMonitor::next_event`] in a loop, optionally servicing pending
//! S-meter reads between events. Drop the monitor to resume ordinary CAT
//! commands or transfer the radio into another session. Ordinary CAT
//! commands route already buffered frames to subscribers before writing.
//! A partial frame has one command timeout to complete. A timeout leaves
//! CAT blocked for recovery without sending the new command.
//!
//! ```no_run
//! use kenwood_thd75::{Error, MonitorEvent, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn listen(radio: &mut Radio<impl Transport>) -> Result<(), Error> {
//!     let mut monitor = radio.monitor();
//!     loop {
//!         match monitor.next_event().await? {
//!             MonitorEvent::Notification { response, .. } => println!("{response:?}"),
//!             MonitorEvent::Lagged { missed } => eprintln!("Missed {missed} notifications"),
//!             _ => {}
//!         }
//!         monitor.sample_pending().await?;
//!     }
//! }
//! ```

use std::collections::HashSet;

use kenwood_transport::Transport;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

use super::{CatState, LinkState, McpPhase, Radio};
use crate::protocol::{self, Response};
use crate::types::Band;
use crate::{BandState, Error, StateChange, StateMonitor};

/// One delivered CAT update or a gap in the monitor's subscription.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum MonitorEvent {
    /// A typed notification, including meter samples requested by this monitor.
    Notification {
        /// CAT response in receive order.
        response: Response,
        /// Effect on the per-band snapshot, if any.
        change: Option<StateChange>,
    },
    /// The broadcast queue overflowed. Both band snapshots have been reset.
    Lagged {
        /// Number of missed notifications before the oldest retained one.
        missed: u64,
    },
}

/// The only CAT reader while it borrows the radio.
///
/// Creation and drop perform no I/O. Auto-information is a radio setting.
/// Save it before enabling it and restore it explicitly after the borrow ends.
#[derive(Debug)]
pub struct CatMonitor<'a, T: Transport> {
    radio: &'a mut Radio<T>,
    notifications: Receiver<Response>,
    state: StateMonitor,
    pending: HashSet<Band>,
}

impl<T: Transport> Radio<T> {
    /// Subscribe to CAT notifications and borrow the connection for idle reads.
    ///
    /// The snapshots start empty. Poll [`CatMonitor::next_event`] to process
    /// complete frames, including any buffered after a previous command.
    /// No background task runs when the monitor is idle.
    pub fn monitor(&mut self) -> CatMonitor<'_, T> {
        CatMonitor {
            notifications: self.subscribe(),
            radio: self,
            state: StateMonitor::new(),
            pending: HashSet::new(),
        }
    }

    /// A frame that began before dispatch cannot answer the new command.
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
        // A transport may repeatedly return immediately, even for noise.
        tokio::task::yield_now().await;
        Ok(())
    }

    fn fail_idle_read(&mut self) {
        self.cat_state = CatState::RecoveryRequired;
        let _previous = self.link_state_tx.send_replace(LinkState::Down);
    }
}

impl<T: Transport> CatMonitor<'_, T> {
    /// Latest observed state for this band. A gap resets all fields to unknown.
    #[must_use]
    pub const fn band(&self, band: Band) -> &BandState {
        self.state.band(band)
    }

    /// Enable auto-information while retaining notifications that arrive
    /// before the acknowledgement. [`Radio::set_auto_info`] uses separate
    /// command timeouts for writing and reading. A bare acknowledgement
    /// requires a second exchange to check the setting. Cancellation after
    /// dispatch and before a correlated reply requires recovery.
    ///
    /// # Errors
    ///
    /// Returns any error from [`Radio::set_auto_info`]. A failed or cancelled
    /// command may have changed the setting on the radio.
    pub async fn enable_auto_info(&mut self) -> Result<(), Error> {
        self.radio.set_auto_info(true).await
    }

    /// Wait for the next typed CAT notification without sending a command.
    ///
    /// This read has no deadline. A pending call can be cancelled in
    /// `tokio::select!`. Partial frames remain in the radio's codec. Each
    /// parsed frame is also published to [`Radio::subscribe`] listeners.
    /// Unparseable complete frames are discarded. After a gap, the next call
    /// resumes at the oldest retained notification.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpInterrupted`], [`Error::MemoryReadStreamPoisoned`]
    /// or [`Error::CatRecoveryRequired`] before reading an unavailable CAT
    /// stream. [`Error::Transport`] reports a read failure or EOF, and
    /// [`Error::Protocol`] reports an oversized frame. Both require recovery.
    pub async fn next_event(&mut self) -> Result<MonitorEvent, Error> {
        if self.radio.mcp_phase != McpPhase::Inactive {
            return Err(Error::McpInterrupted);
        }
        self.radio.require_cat_ready()?;
        loop {
            match self.notifications.try_recv() {
                Ok(response) => {
                    let change = self.state.apply(&response);
                    match change {
                        Some(StateChange::BecameBusy { band }) => {
                            let _new = self.pending.insert(band);
                        }
                        Some(StateChange::BecameIdle { band } | StateChange::SMeter { band }) => {
                            let _removed = self.pending.remove(&band);
                        }
                        _ => {}
                    }
                    return Ok(MonitorEvent::Notification { response, change });
                }
                Err(TryRecvError::Lagged(missed)) => {
                    self.radio.health.record_lag(missed);
                    self.state = StateMonitor::new();
                    self.pending.clear();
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

    /// Service at most one outstanding squelch opening in band order.
    ///
    /// Call after each event. Buffered updates take priority so a queued
    /// close, a pushed meter reading or a notification gap cancels the
    /// request. Each opening permits one `SM` command. The result is
    /// published after any interleaved notifications and reaches the
    /// snapshot through [`Self::next_event`].
    ///
    /// # Errors
    ///
    /// Returns the error from [`Radio::get_smeter`] on a failed exchange.
    /// Writing and reading each have one command timeout. Cancellation
    /// after the write begins blocks CAT until recovery.
    pub async fn sample_pending(&mut self) -> Result<(), Error> {
        if self.pending.is_empty()
            || !self.notifications.is_empty()
            || self.radio.publish_buffered()
            || !self.radio.codec.is_empty()
        {
            return Ok(());
        }
        if let Some(band) = Band::ALL.into_iter().find(|band| self.pending.remove(band)) {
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
