//! The dashboard: the state of both bands, kept up to date while it runs.
//!
//! It reads everything at the start and every 15 seconds. In between, the radio
//! reports changes of the frequency, mode, squelch and reception by itself (CAT
//! `AI`), and each time a squelch opens the signal strength is read once.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_thd75::protocol::Response;
use kenwood_thd75::radio::live_gps::LiveGpsFix;
use kenwood_thd75::types::{Band, Frequency, SquelchLevel};
use kenwood_thd75::{BandState, Error, LinkHealth, MonitorEvent, MonitorSubscription, Radio};
use kenwood_transport::Transport;
use nmea_codec::FixKind;
use tokio::sync::watch;

use crate::automation::not_checked;
use crate::{AutomationError, VfoBand};

#[cfg(test)]
pub(crate) mod tests;

/// A position from the radio's GPS receiver.
///
/// Fields are `None` if the radio's NMEA sentences did not have them.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct DashboardPosition {
    /// Latitude in decimal degrees, north positive.
    pub latitude: f64,
    /// Longitude in decimal degrees, east positive.
    pub longitude: f64,
    /// Speed over ground in knots.
    pub speed_knots: Option<f64>,
    /// Altitude above mean sea level in meters.
    pub altitude_meters: Option<f64>,
    /// Course over ground in degrees from true north.
    pub course_degrees: Option<f64>,
    /// Satellites that were used.
    pub satellites: Option<u8>,
    /// Fix quality of the NMEA sentence `GGA`: 1 GPS, 2 differential GPS.
    pub quality: Option<u8>,
    /// Milliseconds since the position was received, rounded up.
    pub age_ms: u64,
}

/// State of a band.
///
/// A field is `None` if the radio did not tell it, or after messages were lost,
/// until the next reading.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardBand {
    /// Receive frequency in hertz.
    pub frequency_hz: Option<u32>,
    /// Mode, such as `FM` or `DV`.
    pub mode: Option<String>,
    /// Squelch level, 0 to 6.
    pub squelch: Option<u8>,
    /// Whether the squelch is open. `None` until it changes for the first time.
    pub busy: Option<bool>,
    /// Signal strength: `S0`, `S1`, `S3`, `S5`, `S7` or `S9`. Read once when the
    /// squelch opens, and `S0` while it is closed.
    pub meter: Option<String>,
}

/// State of the radio.
///
/// `refreshes` and `notifications` count from the start of the dashboard,
/// `gps_reports` from the start of the connection or of the GPS output, the
/// other counters from the start of the session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardSnapshot {
    /// Band A.
    pub band_a: DashboardBand,
    /// Band B.
    pub band_b: DashboardBand,
    /// Selected band.
    pub selected: Option<VfoBand>,
    /// `Dual Band` or `Single Band`.
    pub display: Option<String>,
    /// Battery: `Empty`, `1/3`, `2/3`, `Full` or `Charging`.
    pub battery: Option<String>,
    /// Whether the GPS receiver is on.
    pub gps_enabled: Option<bool>,
    /// Whether the radio sends NMEA sentences to its PC interface.
    pub gps_output: Option<bool>,
    /// Sentences `GGA` and `RMC` that were received, also those without a position.
    pub gps_reports: u64,
    /// Position that APRS uses: `GPS`, or `My Position 1` to `My Position 5`.
    pub position_source: Option<String>,
    /// Mode of the TNC with its band, such as `APRS · Band A`, or `Off`.
    pub packet_mode: Option<String>,
    /// How APRS beacons are sent: `Manual`, `PTT`, `Auto` or `SmartBeaconing`.
    pub beacon: Option<String>,
    /// Whether the dashboard turned auto information on and will turn it off again.
    pub temporary_ai: bool,
    /// Complete readings, one at the start and one every 15 seconds.
    pub refreshes: u64,
    /// Changes that the radio reported by itself.
    pub notifications: u64,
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
    /// Messages of the radio that were lost because too many waited.
    pub missed_notifications: u64,
    /// Time of the last command in microseconds.
    pub last_latency_us: Option<u64>,
    /// Time of the slowest command in microseconds.
    pub max_latency_us: Option<u64>,
}

/// One run of the dashboard.
///
/// Pass it to
/// [`AutomationController::monitor_dashboard`](crate::AutomationController::monitor_dashboard)
/// once, and read it meanwhile. Reading does not wait for the radio.
#[derive(Debug, uniffi::Object)]
pub struct DashboardSession {
    used: AtomicBool,
    stopped: watch::Sender<bool>,
    latest: watch::Sender<Option<DashboardSnapshot>>,
    position: watch::Sender<Option<LiveGpsFix>>,
}

#[uniffi::export]
impl DashboardSession {
    /// Make a session that has not begun.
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

    /// Return the latest state, or `None` before the first reading has ended. The
    /// last state stays when the dashboard has stopped.
    #[must_use]
    pub fn snapshot(&self) -> Option<DashboardSnapshot> {
        self.latest.borrow().clone()
    }

    /// Return the latest position if it is less than ten seconds old and the
    /// dashboard runs.
    ///
    /// The radio sends one only if its GPS receiver and PC output are on, the
    /// output goes to this interface, and `GGA` and `RMC` are among its sentences.
    /// The dashboard changes none of these settings.
    #[must_use]
    pub fn position(&self) -> Option<DashboardPosition> {
        let live = (*self.position.borrow())?;
        let age_ms = u64::try_from(live.age().as_nanos().div_ceil(1_000_000)).ok()?;
        let fix = live.fix();
        (age_ms < 10_000).then(|| DashboardPosition {
            latitude: fix.position().latitude.degrees(),
            longitude: fix.position().longitude.degrees(),
            speed_knots: fix.speed_knots(),
            course_degrees: fix.course_degrees(),
            altitude_meters: fix.altitude_meters(),
            satellites: fix.satellites(),
            quality: fix.kind().and_then(FixKind::digit),
            age_ms,
        })
    }

    /// End the dashboard after the command that runs now.
    ///
    /// The radio can be used again when
    /// [`AutomationController::monitor_dashboard`](crate::AutomationController::monitor_dashboard)
    /// has returned.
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
            return Err(failure("This dashboard was used before. Start it again."));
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
                let before = result
                    .as_ref()
                    .err()
                    .map_or_else(String::new, |e| format!("; before that: {e}"));
                return Err(not_checked(
                    "the dashboard",
                    format!("it can still report its changes without being asked: {error}{before}"),
                ));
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
                // What the radio sent before the last answer belongs into this
                // snapshot.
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

    /// Run a command, unless the dashboard was stopped. `None` if the radio refuses
    /// it in its present mode.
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
