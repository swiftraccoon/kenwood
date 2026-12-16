//! Exclusive live CAT reception with saved auto-information state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_thd75::protocol::Response;
use kenwood_thd75::radio::live_gps::LiveGpsFix;
use kenwood_thd75::types::{Band, Frequency, SquelchLevel};
use kenwood_thd75::{BandState, Error, LinkHealth, MonitorEvent, MonitorSubscription, Radio};
use kenwood_transport::Transport;
use tokio::sync::watch;

use crate::{AutomationError, VfoBand};

#[cfg(test)]
pub(crate) mod tests;

/// A recent NMEA fix received on the radio link. Optional fields come only
/// from decoded sentences. The age is measured when Swift requests the fix.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct DashboardPosition {
    /// Latitude in decimal degrees, positive north.
    pub latitude: f64,
    /// Longitude in decimal degrees, positive east.
    pub longitude: f64,
    /// Ground speed in knots.
    pub speed_knots: Option<f64>,
    /// Altitude above mean sea level in metres.
    pub altitude_meters: Option<f64>,
    /// True course in degrees.
    pub course_degrees: Option<f64>,
    /// Satellites used in the fix.
    pub satellites: Option<u8>,
    /// NMEA fix quality code.
    pub quality: Option<u8>,
    /// Elapsed milliseconds since the last position, rounded up.
    pub age_ms: u64,
}

/// The last observed receive state for one band. Missing fields represent
/// unavailable or unobserved values, including after a notification gap.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardBand {
    /// Receive frequency in hertz.
    pub frequency_hz: Option<u32>,
    /// Operating mode from MD.
    pub mode: Option<String>,
    /// Configured squelch threshold from zero through six.
    pub squelch: Option<u8>,
    /// Last pushed BY state. Unknown until a notification arrives.
    pub busy: Option<bool>,
    /// S-meter label, zero while closed and unknown before an opening sample.
    pub meter: Option<String>,
}

/// A snapshot of the open dashboard. CAT counters span the controller
/// connection, including work completed before the dashboard started.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardSnapshot {
    /// Current Band A observations.
    pub band_a: DashboardBand,
    /// Current Band B observations.
    pub band_b: DashboardBand,
    /// Selected band at the last status refresh.
    pub selected: Option<VfoBand>,
    /// Single or dual display configuration.
    pub display: Option<String>,
    /// Battery state reported by BL.
    pub battery: Option<String>,
    /// Whether the built-in GPS receiver is enabled. This is independent of fix quality.
    pub gps_enabled: Option<bool>,
    /// Whether GPS output to the configured PC port is enabled.
    pub gps_output: Option<bool>,
    /// Parsed GGA and RMC reports on this connection, including void fixes.
    /// Reconnection or disabling GPS or PC output resets the counter.
    pub gps_reports: u64,
    /// Selected APRS position source.
    pub position_source: Option<String>,
    /// Packet mode and configured data band when active.
    pub packet_mode: Option<String>,
    /// APRS beacon control setting.
    pub beacon: Option<String>,
    /// True when the dashboard temporarily enabled auto information.
    pub temporary_ai: bool,
    /// Number of completed periodic status reads for this dashboard.
    pub refreshes: u64,
    /// Number of delivered CAT notifications during this dashboard.
    pub notifications: u64,
    /// Completed typed CAT commands including failures.
    pub exchanges: u64,
    /// Typed CAT exchanges that failed.
    pub errors: u64,
    /// CAT command timeouts within the error count.
    pub timeouts: u64,
    /// Reconnect attempts.
    pub reconnects: u64,
    /// Reconnects that restored the cached CAT state.
    pub restored: u64,
    /// Monitor queue entries lost to overflow.
    pub missed_notifications: u64,
    /// Time in microseconds for the last completed CAT exchange.
    pub last_latency_us: Option<u64>,
    /// Slowest completed CAT exchange in microseconds.
    pub max_latency_us: Option<u64>,
}

/// One dashboard run. Create a new session for each start. Reading the
/// latest observation never sends a command or consumes an event.
#[derive(Debug, uniffi::Object)]
pub struct DashboardSession {
    used: AtomicBool,
    stopped: watch::Sender<bool>,
    latest: watch::Sender<Option<DashboardSnapshot>>,
    position: watch::Sender<Option<LiveGpsFix>>,
}

#[uniffi::export]
impl DashboardSession {
    /// Create a session without starting radio I/O.
    #[must_use]
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            used: AtomicBool::new(false),
            stopped: watch::Sender::new(false),
            latest: watch::Sender::new(None),
            position: watch::Sender::new(None),
        })
    }

    /// Return the latest observation, or `None` until startup has completed.
    /// The last sample is retained after stopping.
    #[must_use]
    pub fn snapshot(&self) -> Option<DashboardSnapshot> {
        self.latest.borrow().clone()
    }

    /// Return the latest valid fix for up to ten seconds from reception.
    /// Reads the local cache without enabling the receiver, changing output
    /// routing or sending any radio command.
    #[must_use]
    pub fn position(&self) -> Option<DashboardPosition> {
        let fix = (*self.position.borrow())?;
        let age_ms = u64::try_from(fix.age().as_nanos().div_ceil(1_000_000)).ok()?;
        (age_ms < 10_000).then(|| DashboardPosition {
            latitude: fix.latitude_degrees(),
            longitude: fix.longitude_degrees(),
            speed_knots: fix.speed_knots(),
            course_degrees: fix.course_degrees(),
            altitude_meters: fix.altitude_meters(),
            satellites: fix.satellites(),
            quality: fix.quality(),
            age_ms,
        })
    }

    /// Request shutdown at the next safe boundary. Wait for
    /// [`crate::AutomationController::monitor_dashboard`] to finish before
    /// resuming control. Calling this more than once has no further effect.
    pub fn stop(&self) {
        let _prior = self.stopped.send_replace(true);
    }
}

fn failure(error: impl std::fmt::Display) -> AutomationError {
    AutomationError::Dashboard {
        detail: error.to_string(),
    }
}

impl DashboardSession {
    pub(crate) fn claim(&self) -> Result<(), AutomationError> {
        if self.used.swap(true, Ordering::AcqRel) || *self.stopped.borrow() {
            return Err(failure("Start a new dashboard session."));
        }
        Ok(())
    }

    pub(crate) async fn run<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<(), AutomationError> {
        if *self.stopped.borrow() {
            return Ok(());
        }
        let _identity = radio.get_serial_information().await.map_err(failure)?;
        if *self.stopped.borrow() {
            return Ok(());
        }
        let temporary = !radio.get_auto_info().await.map_err(failure)?;
        if *self.stopped.borrow() {
            return Ok(());
        }

        let result = self.observe(radio, temporary).await;
        let _last_fix = self.position.send_replace(None);
        if temporary {
            let restore = radio.disable_auto_info_after_monitor().await;
            if let Err(error) = restore {
                let detail = result
                    .as_ref()
                    .err()
                    .map_or_else(String::new, |e| format!("{e}. "));
                return Err(AutomationError::AutomationRestoration {
                    operation: "Live dashboard".to_owned(),
                    detail: format!("{detail}Auto information may still be enabled. {error}"),
                });
            }
        }
        result.map_err(failure)
    }

    async fn observe<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        temporary: bool,
    ) -> Result<(), Error> {
        let mut stop = self.stopped.subscribe();
        let mut monitor = radio.monitor();
        if temporary {
            monitor.enable_auto_info().await?;
        }
        let mut paused = monitor.pause();
        let mut refreshes = 0u64;
        let mut notifications = 0u64;
        let mut position_tick = tokio::time::interval(Duration::from_millis(500));
        position_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        while !*stop.borrow() {
            let mut sample = Observation::read(radio, &paused, self).await?;
            if *stop.borrow() {
                return Ok(());
            }
            refreshes = refreshes.saturating_add(1);
            let refresh = tokio::time::sleep(Duration::from_secs(15));
            tokio::pin!(refresh);
            loop {
                let _old_fix = self.position.send_replace(radio.live_gps_fix());
                // Apply everything that was queued before the last command
                // reply before publishing the initial snapshot.
                if paused.queued_notifications() == 0 {
                    let report = sample.snapshot(
                        &paused,
                        radio.link_health(),
                        radio.gps_report_count(),
                        temporary,
                        refreshes,
                        notifications,
                    );
                    let _old = self.latest.send_replace(Some(report));
                }
                let mut current = radio.resume_monitor(paused);
                let event = tokio::select! {
                    biased;
                    _ = stop.wait_for(|value| *value) => return Ok(()),
                    () = &mut refresh => {
                        paused = current.pause();
                        break;
                    }
                    _ = position_tick.tick() => {
                        paused = current.pause();
                        continue;
                    }
                    event = current.next_event() => event?,
                };
                if matches!(event, MonitorEvent::Notification { .. }) {
                    notifications = notifications.saturating_add(1);
                }
                sample.apply(&event);
                if *stop.borrow() {
                    return Ok(());
                }
                let _sample = self.query(current.sample_pending()).await?;
                paused = current.pause();
            }
        }
        Ok(())
    }

    /// Finish an outstanding command even after a stop, then skip all
    /// remaining reads. A framed refusal affects only the queried field.
    async fn query<T>(
        &self,
        command: impl Future<Output = Result<T, Error>>,
    ) -> Result<Option<T>, Error> {
        if *self.stopped.borrow() {
            return Ok(None);
        }
        match command.await {
            Ok(value) => Ok(Some(value)),
            Err(Error::NotAvailableInCurrentMode { .. } | Error::CommandRejected { .. }) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

struct BandReading {
    state: BandState,
    before_frequency: usize,
    before_mode: usize,
    before_squelch: usize,
}

impl BandReading {
    async fn read<T: Transport>(
        radio: &mut Radio<T>,
        subscription: &MonitorSubscription,
        band: Band,
        session: &DashboardSession,
    ) -> Result<Self, Error> {
        let frequency = session.query(radio.get_frequency(band)).await?;
        let before_frequency = subscription.queued_notifications();
        let mode = session.query(radio.get_operating_mode(band)).await?;
        let before_mode = subscription.queued_notifications();
        let squelch = session.query(radio.get_squelch(band)).await?;
        Ok(Self {
            state: BandState {
                frequency,
                mode,
                squelch,
                ..BandState::default()
            },
            before_frequency,
            before_mode,
            before_squelch: subscription.queued_notifications(),
        })
    }

    fn after_gap(&mut self, received: usize) {
        if received > self.before_frequency {
            self.state.frequency = None;
        }
        if received > self.before_mode {
            self.state.mode = None;
        }
        if received > self.before_squelch {
            self.state.squelch = None;
        }
    }

    fn display(&self, gate: &BandState) -> DashboardBand {
        DashboardBand {
            frequency_hz: self.state.frequency.map(Frequency::as_hz),
            mode: self.state.mode.map(|mode| mode.to_string()),
            squelch: self.state.squelch.map(SquelchLevel::as_raw),
            busy: gate.busy,
            meter: gate
                .busy
                .and(gate.s_meter)
                .map(|meter| meter.s_unit().to_owned()),
        }
    }
}

struct Observation {
    a: BandReading,
    b: BandReading,
    delivered: usize,
    selected: Option<VfoBand>,
    display: Option<String>,
    battery: Option<String>,
    gps_enabled: Option<bool>,
    gps_output: Option<bool>,
    position_source: Option<String>,
    packet_mode: Option<String>,
    beacon: Option<String>,
}

impl Observation {
    async fn read<T: Transport>(
        radio: &mut Radio<T>,
        subscription: &MonitorSubscription,
        session: &DashboardSession,
    ) -> Result<Self, Error> {
        let a = BandReading::read(radio, subscription, Band::A, session).await?;
        let b = BandReading::read(radio, subscription, Band::B, session).await?;
        let selected = session.query(radio.get_band()).await?.map(VfoBand::from);
        let display = session
            .query(radio.get_band_mode())
            .await?
            .map(|mode| mode.to_string());
        let battery = session
            .query(radio.get_battery_level())
            .await?
            .map(|level| level.to_string());
        let gps = session.query(radio.get_gps_settings()).await?;
        let position_source =
            session
                .query(radio.get_my_position_selection())
                .await?
                .map(|position| match position.as_raw() {
                    0 => "GPS".to_owned(),
                    slot => format!("My Position {slot}"),
                });
        let packet_mode = session.query(radio.get_tnc_mode()).await?.map(|tnc| {
            if tnc.mode == kenwood_thd75::types::TncMode::Off {
                "Off".to_owned()
            } else {
                format!("{} · {}", tnc.mode, tnc.data_band)
            }
        });
        let beacon = session
            .query(radio.get_beacon_mode())
            .await?
            .map(|mode| mode.to_string());
        Ok(Self {
            a,
            b,
            delivered: 0,
            selected,
            display,
            battery,
            gps_enabled: gps.map(kenwood_thd75::types::GpsSettings::enabled),
            gps_output: gps.map(kenwood_thd75::types::GpsSettings::pc_output),
            position_source,
            packet_mode,
            beacon,
        })
    }

    fn apply(&mut self, event: &MonitorEvent) {
        match event {
            MonitorEvent::Lagged { missed } => {
                self.delivered = self
                    .delivered
                    .saturating_add(usize::try_from(*missed).unwrap_or(usize::MAX));
                self.a.after_gap(self.delivered);
                self.b.after_gap(self.delivered);
            }
            MonitorEvent::Notification { response, .. } => {
                self.delivered = self.delivered.saturating_add(1);
                let state = match response {
                    Response::Frequency { band, .. }
                    | Response::OperatingMode { band, .. }
                    | Response::Squelch { band, .. } => match band {
                        Band::A => &mut self.a,
                        Band::B => &mut self.b,
                    },
                    _ => return,
                };
                match *response {
                    Response::Frequency { frequency, .. }
                        if self.delivered > state.before_frequency =>
                    {
                        state.state.frequency = Some(frequency);
                    }
                    Response::OperatingMode { mode, .. } if self.delivered > state.before_mode => {
                        state.state.mode = Some(mode);
                    }
                    Response::Squelch { level, .. } if self.delivered > state.before_squelch => {
                        state.state.squelch = Some(level);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn snapshot(
        &self,
        subscription: &MonitorSubscription,
        health: LinkHealth,
        gps_reports: u64,
        temporary_ai: bool,
        refreshes: u64,
        notifications: u64,
    ) -> DashboardSnapshot {
        let micros = |duration: Duration| u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
        DashboardSnapshot {
            band_a: self.a.display(subscription.band(Band::A)),
            band_b: self.b.display(subscription.band(Band::B)),
            selected: self.selected,
            display: self.display.clone(),
            battery: self.battery.clone(),
            gps_enabled: self.gps_enabled,
            gps_output: self.gps_output,
            gps_reports,
            position_source: self.position_source.clone(),
            packet_mode: self.packet_mode.clone(),
            beacon: self.beacon.clone(),
            temporary_ai,
            refreshes,
            notifications,
            exchanges: health.exchanges,
            errors: health.errors,
            timeouts: health.timeouts,
            reconnects: health.reconnects,
            restored: health.restored,
            missed_notifications: health.missed_notifications,
            last_latency_us: health.last_latency.map(micros),
            max_latency_us: health.max_latency.map(micros),
        }
    }
}
