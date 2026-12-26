//! When a moving station sends its position.

use std::time::{Duration, Instant};

use thiserror::Error;

use crate::error::AprsError;
use crate::units::{Heading, Speed};

/// Which parameters of `SmartBeaconing` do not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SmartBeaconingConfigError {
    /// The low speed is zero.
    #[error("low speed must be positive")]
    ZeroLowSpeed,
    /// The high speed is below the low speed.
    #[error("high speed must be greater than or equal to low speed")]
    ReversedSpeedThresholds,
    /// The slow rate is zero.
    #[error("slow beacon interval must be nonzero")]
    ZeroSlowInterval,
    /// The fast rate is zero.
    #[error("fast beacon interval must be nonzero")]
    ZeroFastInterval,
    /// The turn slope is negative, infinite or no number.
    #[error("turn slope must be finite and non-negative")]
    InvalidTurnSlope,
    /// The turn slope is so great that the turn at low speed is infinite.
    #[error("turn-slope calculation exceeds the finite degree range")]
    TurnAdjustmentOverflow,
    /// The smallest turn is above 120 degrees.
    #[error("minimum turn angle must not exceed 120 degrees")]
    TurnMinimumTooLarge,
    /// The time between two beacons at low speed is above `u32::MAX` seconds.
    #[error("interpolated interval exceeds the u32 second range")]
    IntervalOverflow,
}

/// The parameters of [`SmartBeaconing`].
///
/// | Field | TH-D75 menu | Default |
/// |---|---|---|
/// | `low_speed` | 530, Low Speed | 5 mph |
/// | `high_speed` | 530, High Speed | 70 mph |
/// | `slow_rate_secs` | 531, Slow Rate | 30 minutes |
/// | `fast_rate_secs` | 532, Fast Rate | 120 seconds |
/// | `turn_minimum` | 533, Turn Angle | 28 degrees |
/// | `turn_slope` | 534, Turn Slope | 26 for speeds in mph |
/// | `turn_time_secs` | 535, Turn Time | 60 seconds |
///
/// The defaults are those of a TH-D75A with firmware 1.03. Its menus count
/// speeds in the unit of Menu 970, here mph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmartBeaconingParameters {
    /// The speed below which the slow rate applies. It is above zero.
    pub low_speed: Speed,
    /// The speed from which on the fast rate applies.
    pub high_speed: Speed,
    /// The seconds between two beacons of a station that is slow or stands. Not
    /// zero.
    pub slow_rate_secs: u32,
    /// The seconds between two beacons of a fast station. Not zero.
    pub fast_rate_secs: u32,
    /// How much greater a turn has to be at low speed, for speeds in km/h. That
    /// is the value of a radio that shows mph times 1.609344.
    pub turn_slope: f64,
    /// The turn that is a reason for a beacon at very high speed, at most 120
    /// degrees.
    pub turn_minimum: Heading,
    /// The seconds after a beacon in which a turn is no reason for the next one.
    pub turn_time_secs: u32,
}

/// Parameters of [`SmartBeaconing`] that fit together. The default is in the
/// table of [`SmartBeaconingParameters`].
#[derive(Debug, Clone, PartialEq)]
pub struct SmartBeaconingConfig {
    low_speed: Speed,
    high_speed: Speed,
    slow_rate_secs: u32,
    fast_rate_secs: u32,
    turn_slope: f64,
    turn_minimum: Heading,
    turn_time_secs: u32,
}

impl SmartBeaconingConfig {
    /// Check the parameters.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidSmartBeaconingConfig`] with the parameter
    /// that does not fit.
    pub fn new(parameters: SmartBeaconingParameters) -> Result<Self, AprsError> {
        let SmartBeaconingParameters {
            low_speed,
            high_speed,
            slow_rate_secs,
            fast_rate_secs,
            turn_slope,
            turn_minimum,
            turn_time_secs,
        } = parameters;
        if low_speed.as_kmh() <= 0.0 {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::ZeroLowSpeed,
            ));
        }
        if high_speed < low_speed {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::ReversedSpeedThresholds,
            ));
        }
        if slow_rate_secs == 0 {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::ZeroSlowInterval,
            ));
        }
        if fast_rate_secs == 0 {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::ZeroFastInterval,
            ));
        }
        if !turn_slope.is_finite() || turn_slope < 0.0 {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::InvalidTurnSlope,
            ));
        }
        let maximum_turn_adjustment = (turn_slope * 10.0) / low_speed.as_kmh();
        if !maximum_turn_adjustment.is_finite() {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::TurnAdjustmentOverflow,
            ));
        }
        if turn_minimum.as_degrees() > 120.0 {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::TurnMinimumTooLarge,
            ));
        }

        let maximum_interpolated_interval =
            f64::from(fast_rate_secs) * (high_speed.as_kmh() / low_speed.as_kmh());
        if !maximum_interpolated_interval.is_finite()
            || maximum_interpolated_interval > f64::from(u32::MAX)
        {
            return Err(AprsError::InvalidSmartBeaconingConfig(
                SmartBeaconingConfigError::IntervalOverflow,
            ));
        }

        Ok(Self {
            low_speed,
            high_speed,
            slow_rate_secs,
            fast_rate_secs,
            turn_slope,
            turn_minimum,
            turn_time_secs,
        })
    }

    /// Return the speed below which the slow rate applies.
    #[must_use]
    pub const fn low_speed(&self) -> Speed {
        self.low_speed
    }

    /// Return the speed from which on the fast rate applies.
    #[must_use]
    pub const fn high_speed(&self) -> Speed {
        self.high_speed
    }

    /// Return the seconds between two beacons of a slow station.
    #[must_use]
    pub const fn slow_rate_secs(&self) -> u32 {
        self.slow_rate_secs
    }

    /// Return the seconds between two beacons of a fast station.
    #[must_use]
    pub const fn fast_rate_secs(&self) -> u32 {
        self.fast_rate_secs
    }

    /// Return the turn slope for speeds in km/h.
    #[must_use]
    pub const fn turn_slope(&self) -> f64 {
        self.turn_slope
    }

    /// Return the smallest turn that is a reason for a beacon.
    #[must_use]
    pub const fn turn_minimum(&self) -> Heading {
        self.turn_minimum
    }

    /// Return the seconds after a beacon in which a turn is no reason for the
    /// next one.
    #[must_use]
    pub const fn turn_time_secs(&self) -> u32 {
        self.turn_time_secs
    }
}

impl Default for SmartBeaconingConfig {
    fn default() -> Self {
        let low_speed = Speed::from_kmh(8.046_72)
            .unwrap_or_else(|_| unreachable!("the default low speed is valid"));
        let high_speed = Speed::from_kmh(112.654_08)
            .unwrap_or_else(|_| unreachable!("the default high speed is valid"));
        let turn_minimum =
            Heading::new(28.0).unwrap_or_else(|_| unreachable!("the default turn angle is valid"));
        Self::new(SmartBeaconingParameters {
            low_speed,
            high_speed,
            slow_rate_secs: 1800,
            fast_rate_secs: 120,
            turn_slope: 41.842_944,
            turn_minimum,
            turn_time_secs: 60,
        })
        .unwrap_or_else(|_| unreachable!("the default SmartBeaconing configuration is valid"))
    }
}

impl TryFrom<SmartBeaconingParameters> for SmartBeaconingConfig {
    type Error = AprsError;
    fn try_from(parameters: SmartBeaconingParameters) -> Result<Self, Self::Error> {
        Self::new(parameters)
    }
}

impl From<SmartBeaconingConfig> for SmartBeaconingParameters {
    fn from(config: SmartBeaconingConfig) -> Self {
        Self {
            low_speed: config.low_speed,
            high_speed: config.high_speed,
            slow_rate_secs: config.slow_rate_secs,
            fast_rate_secs: config.fast_rate_secs,
            turn_slope: config.turn_slope,
            turn_minimum: config.turn_minimum,
            turn_time_secs: config.turn_time_secs,
        }
    }
}

/// Why a beacon is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BeaconReason {
    /// None was sent yet.
    First,
    /// The time for the speed is over since the last one.
    TimeExpired,
    /// The station has turned.
    Turn,
}

/// What [`SmartBeaconing`] knows about the last beacon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeaconState {
    /// None was sent yet.
    Uninitialized,
    /// One was sent.
    Running {
        /// When it was sent.
        last_beacon_time: Instant,
        /// The heading of the station at that time, if it was known.
        last_heading: Option<Heading>,
        /// The speed of the station at that time, if it was known.
        last_speed: Option<Speed>,
    },
}

/// Decides when a moving station sends its position: more often the faster it
/// goes, and early after a turn.
///
/// This is version 2.1 of the algorithm of the `HamHUD`, by Tony Arnerich
/// (KD7TA) and Steve Bragg (KA9MVA). The parameters are those of
/// [`SmartBeaconingParameters`].
///
/// | Speed | Time between two beacons |
/// |---|---|
/// | below `low_speed` | `slow_rate_secs` |
/// | below `high_speed` | `fast_rate_secs` × `high_speed` / speed |
/// | from `high_speed` on | `fast_rate_secs` |
///
/// Above `low_speed`, a turn is a reason for a beacon as soon as
/// `turn_time_secs` are over since the last one. The faster the station is, the
/// smaller a turn can be:
///
/// ```text
/// turn_minimum + 10 * turn_slope / speed in km/h, at most 120 degrees
/// ```
///
/// ```
/// use aprs::{BeaconReason, Heading, SmartBeaconing, SmartBeaconingConfig, Speed};
/// use std::time::{Duration, Instant};
///
/// let mut beacon = SmartBeaconing::new(SmartBeaconingConfig::default());
/// let speed = Speed::from_kmh(50.0)?;
/// let north = Some(Heading::new(0.0)?);
/// let start = Instant::now();
/// assert_eq!(beacon.beacon_reason(speed, north, start), Some(BeaconReason::First));
/// // Transmit the position, then:
/// beacon.beacon_sent_with(speed, north, start);
///
/// let later = start + Duration::from_secs(61);
/// let east = Some(Heading::new(90.0)?);
/// assert_eq!(beacon.beacon_reason(speed, north, later), None);
/// assert_eq!(beacon.beacon_reason(speed, east, later), Some(BeaconReason::Turn));
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug)]
pub struct SmartBeaconing {
    config: SmartBeaconingConfig,
    state: BeaconState,
}

impl SmartBeaconing {
    /// Make one that has sent no beacon yet.
    #[must_use]
    pub const fn new(config: SmartBeaconingConfig) -> Self {
        Self {
            config,
            state: BeaconState::Uninitialized,
        }
    }

    /// Return what is known about the last beacon.
    #[must_use]
    pub const fn state(&self) -> &BeaconState {
        &self.state
    }

    /// Return the parameters.
    #[must_use]
    pub const fn config(&self) -> &SmartBeaconingConfig {
        &self.config
    }

    /// Return whether a beacon is due at `now`, as [`Self::beacon_reason`]
    /// decides.
    #[must_use]
    pub fn should_beacon(&self, speed: Speed, heading: Option<Heading>, now: Instant) -> bool {
        self.beacon_reason(speed, heading, now).is_some()
    }

    /// Return why a beacon is due at `now` for a station with this speed and
    /// heading, or `None` if none is due.
    ///
    /// Without a heading, now or at the last beacon, a turn is no reason.
    #[must_use]
    pub fn beacon_reason(
        &self,
        speed: Speed,
        heading: Option<Heading>,
        now: Instant,
    ) -> Option<BeaconReason> {
        let BeaconState::Running {
            last_beacon_time,
            last_heading,
            ..
        } = self.state
        else {
            return Some(BeaconReason::First);
        };

        let elapsed = now.checked_duration_since(last_beacon_time)?;
        let interval = Duration::from_secs(u64::from(self.compute_interval(speed)));

        if elapsed >= interval {
            return Some(BeaconReason::TimeExpired);
        }

        if speed > self.config.low_speed
            && let Some(last_heading) = last_heading
            && let Some(heading) = heading
        {
            let turn = heading_delta(last_heading, heading);
            if let Some(threshold) = self.current_turn_threshold(speed)
                && turn >= threshold
                && elapsed >= Duration::from_secs(u64::from(self.config.turn_time_secs))
            {
                return Some(BeaconReason::Turn);
            }
        }

        None
    }

    /// Return how many degrees a turn needs at `speed` to be a reason for a
    /// beacon, or `None` up to the low speed, where a turn is none.
    #[must_use]
    pub fn current_turn_threshold(&self, speed: Speed) -> Option<f64> {
        if speed <= self.config.low_speed {
            return None;
        }
        Some(
            (self.config.turn_minimum.as_degrees()
                + (self.config.turn_slope * 10.0) / speed.as_kmh())
            .min(120.0),
        )
    }

    /// Record a beacon that was sent at `now`, with the speed and heading of the
    /// one before.
    pub const fn beacon_sent(&mut self, now: Instant) {
        let (previous_heading, previous_speed) = match self.state {
            BeaconState::Uninitialized => (None, None),
            BeaconState::Running {
                last_heading,
                last_speed,
                ..
            } => (last_heading, last_speed),
        };
        self.state = BeaconState::Running {
            last_beacon_time: now,
            last_heading: previous_heading,
            last_speed: previous_speed,
        };
    }

    /// Record a beacon that was sent at `now`.
    pub const fn beacon_sent_with(&mut self, speed: Speed, heading: Option<Heading>, now: Instant) {
        self.state = BeaconState::Running {
            last_beacon_time: now,
            last_heading: heading,
            last_speed: Some(speed),
        };
    }

    /// Return the seconds between two beacons at the speed of the last one, or
    /// the slow rate if that is not known.
    #[must_use]
    pub fn current_interval_secs(&self) -> u32 {
        match &self.state {
            BeaconState::Running {
                last_speed: Some(s),
                ..
            } => self.compute_interval(*s),
            _ => self.config.slow_rate_secs,
        }
    }

    /// The seconds between two beacons at `speed`.
    fn compute_interval(&self, speed: Speed) -> u32 {
        if speed.as_kmh() <= 0.0 || speed < self.config.low_speed {
            return self.config.slow_rate_secs;
        }
        if speed >= self.config.high_speed {
            return self.config.fast_rate_secs;
        }

        let interval = f64::from(self.config.fast_rate_secs)
            * (self.config.high_speed.as_kmh() / speed.as_kmh());

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "SmartBeaconingConfig accepts no values for which this is above u32::MAX, \
                      and an interval has whole seconds"
        )]
        let interval = interval.round() as u32;
        interval
    }
}

/// The degrees between two headings, 0 to 180.
fn heading_delta(a: Heading, b: Heading) -> f64 {
    let mut delta = (b.as_degrees() - a.as_degrees()).abs();
    if delta > 180.0 {
        delta = 360.0 - delta;
    }
    delta
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn speed(kmh: f64) -> Speed {
        Speed::from_kmh(kmh).unwrap_or_else(|_| unreachable!("test speed is valid"))
    }

    fn heading(degrees: f64) -> Heading {
        Heading::new(degrees).unwrap_or_else(|_| unreachable!("test heading is valid"))
    }

    fn measured_heading(degrees: f64) -> Option<Heading> {
        Heading::new(degrees).ok()
    }

    fn config(
        low_speed_kmh: f64,
        high_speed_kmh: f64,
        slow_rate_secs: u32,
        fast_rate_secs: u32,
        turn_slope: f64,
        turn_minimum_degrees: f64,
        turn_time_secs: u32,
    ) -> SmartBeaconingConfig {
        SmartBeaconingConfig::new(SmartBeaconingParameters {
            low_speed: speed(low_speed_kmh),
            high_speed: speed(high_speed_kmh),
            slow_rate_secs,
            fast_rate_secs,
            turn_slope,
            turn_minimum: heading(turn_minimum_degrees),
            turn_time_secs,
        })
        .unwrap_or_else(|_| unreachable!("test configuration is valid"))
    }

    fn immediate_turn_config() -> SmartBeaconingConfig {
        let defaults = SmartBeaconingConfig::default();
        SmartBeaconingConfig::new(SmartBeaconingParameters {
            low_speed: defaults.low_speed(),
            high_speed: defaults.high_speed(),
            slow_rate_secs: defaults.slow_rate_secs(),
            fast_rate_secs: defaults.fast_rate_secs(),
            turn_slope: defaults.turn_slope(),
            turn_minimum: defaults.turn_minimum(),
            turn_time_secs: 0,
        })
        .unwrap_or_else(|_| unreachable!("zero turn time remains a valid schedule"))
    }

    #[test]
    fn default_config_values() {
        let cfg = SmartBeaconingConfig::default();
        assert!((cfg.low_speed().as_kmh() - 8.046_72).abs() < f64::EPSILON);
        assert!((cfg.high_speed().as_kmh() - 112.654_08).abs() < f64::EPSILON);
        assert_eq!(cfg.slow_rate_secs(), 1800);
        assert_eq!(cfg.fast_rate_secs(), 120);
        assert!((cfg.turn_slope() - 41.842_944).abs() < f64::EPSILON);
        assert!((cfg.turn_minimum().as_degrees() - 28.0).abs() < f64::EPSILON);
        assert_eq!(cfg.turn_time_secs(), 60);
    }

    #[test]
    fn turn_threshold_matches_hamhud_formula() {
        let sb = SmartBeaconing::new(config(5.0, 70.0, 1800, 120, 24.0, 30.0, 60));
        assert_eq!(sb.current_turn_threshold(speed(0.0)), None);
        assert_eq!(sb.current_turn_threshold(speed(5.0)), None);

        // The example of the manual: 30 + (24 * 10) / 60 = 34.
        let t60 = sb
            .current_turn_threshold(speed(60.0))
            .unwrap_or_else(|| unreachable!("60 km/h is above the low threshold"));
        assert!((t60 - 34.0).abs() < 1e-9);

        let t10 = sb
            .current_turn_threshold(speed(10.0))
            .unwrap_or_else(|| unreachable!("10 km/h is above the low threshold"));
        assert!((t10 - 54.0).abs() < 1e-9);
    }

    #[test]
    fn turn_threshold_is_capped_at_120_degrees() {
        let sb = SmartBeaconing::new(config(2.0, 90.0, 1800, 120, 255.0, 90.0, 60));
        assert_eq!(sb.current_turn_threshold(speed(3.0)), Some(120.0));
    }

    #[test]
    fn first_beacon_always_true() {
        let t0 = Instant::now();
        let sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert!(sb.should_beacon(speed(0.0), measured_heading(0.0), t0));
    }

    #[test]
    fn interval_at_low_speed() {
        let sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert_eq!(sb.compute_interval(speed(0.0)), 1800);
        assert_eq!(sb.compute_interval(speed(8.0)), 1800);
        // The formula begins at the low speed itself.
        assert_eq!(sb.compute_interval(speed(8.046_72)), 1680);
    }

    #[test]
    fn interval_at_high_speed() {
        let sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert_eq!(sb.compute_interval(speed(112.654_08)), 120);
        assert_eq!(sb.compute_interval(speed(150.0)), 120);
    }

    #[test]
    fn interval_matches_v103_inverse_speed_examples() {
        let sb = SmartBeaconing::new(config(5.0, 70.0, 1800, 120, 24.0, 30.0, 60));
        assert_eq!(sb.compute_interval(speed(50.0)), 168);
        assert_eq!(sb.compute_interval(speed(30.0)), 280);
        assert_eq!(sb.compute_interval(speed(20.0)), 420);
        assert_eq!(sb.compute_interval(speed(10.0)), 840);
        assert_eq!(sb.compute_interval(speed(5.0)), 1680);
    }

    #[test]
    fn current_interval_without_speed_data() {
        let sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert_eq!(sb.current_interval_secs(), 1800);
    }

    #[test]
    fn current_interval_with_speed_data() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);
        assert_eq!(sb.current_interval_secs(), 120);
    }

    #[test]
    fn beacon_sent_updates_state() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert!(matches!(sb.state(), BeaconState::Uninitialized));
        sb.beacon_sent(t0);
        assert!(matches!(sb.state(), BeaconState::Running { .. }));
    }

    #[test]
    fn beacon_sent_with_stores_heading_and_speed() -> TestResult {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        sb.beacon_sent_with(speed(50.0), measured_heading(270.0), t0);
        let BeaconState::Running {
            last_heading,
            last_speed,
            ..
        } = sb.state()
        else {
            return Err("expected Running state".into());
        };
        let recorded_speed = last_speed.ok_or("expected last_speed to be Some")?;
        let recorded_heading = last_heading.ok_or("expected last_heading to be Some")?;
        assert!((recorded_speed.as_kmh() - 50.0).abs() < f64::EPSILON);
        assert!((recorded_heading.as_degrees() - 270.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn no_beacon_immediately_after_send() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert!(sb.should_beacon(speed(0.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(0.0), measured_heading(0.0), t0);

        assert!(!sb.should_beacon(speed(0.0), measured_heading(0.0), t0));
    }

    #[test]
    fn heading_delta_simple() {
        assert!((heading_delta(heading(0.0), heading(90.0)) - 90.0).abs() < f64::EPSILON);
        assert!((heading_delta(heading(90.0), heading(0.0)) - 90.0).abs() < f64::EPSILON);
    }

    #[test]
    fn heading_delta_wraparound() {
        assert!((heading_delta(heading(350.0), heading(10.0)) - 20.0).abs() < f64::EPSILON);
        assert!((heading_delta(heading(10.0), heading(350.0)) - 20.0).abs() < f64::EPSILON);
    }

    #[test]
    fn heading_delta_opposite() {
        assert!((heading_delta(heading(0.0), heading(180.0)) - 180.0).abs() < f64::EPSILON);
        assert!((heading_delta(heading(90.0), heading(270.0)) - 180.0).abs() < f64::EPSILON);
    }

    #[test]
    fn turn_beacon_not_triggered_at_low_speed() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(immediate_turn_config());

        assert!(sb.should_beacon(speed(3.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(3.0), measured_heading(0.0), t0);

        assert!(!sb.should_beacon(speed(3.0), measured_heading(90.0), t0));
    }

    #[test]
    fn turn_beacon_triggered_at_high_speed() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(immediate_turn_config());

        assert!(sb.should_beacon(speed(120.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);

        assert!(sb.should_beacon(speed(120.0), measured_heading(45.0), t0));
    }

    #[test]
    fn turn_beacon_below_threshold_no_trigger() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(immediate_turn_config());

        assert!(sb.should_beacon(speed(120.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);

        assert!(!sb.should_beacon(speed(120.0), measured_heading(20.0), t0));
    }

    #[test]
    fn time_expired_triggers_beacon_after_interval() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        assert!(sb.should_beacon(speed(0.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(0.0), measured_heading(0.0), t0);

        let later = t0 + Duration::from_secs(1801);
        assert_eq!(
            sb.beacon_reason(speed(0.0), measured_heading(0.0), later),
            Some(BeaconReason::TimeExpired),
        );
    }

    #[test]
    fn invalid_sensor_measurements_cannot_enter_the_algorithm() {
        for invalid_speed in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert!(Speed::from_kmh(invalid_speed).is_err());
        }
        for invalid_heading in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 360.1] {
            assert!(Heading::new(invalid_heading).is_err());
        }
    }

    #[test]
    fn missing_heading_fires_no_turn_beacon() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(immediate_turn_config());
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(sb.beacon_reason(speed(120.0), None, t1), None);

        let mut without_reference = SmartBeaconing::new(immediate_turn_config());
        without_reference.beacon_sent_with(speed(120.0), None, t0);
        assert_eq!(
            without_reference.beacon_reason(speed(120.0), measured_heading(120.0), t1),
            None,
        );
    }

    #[test]
    fn regressing_clock_does_not_panic_or_trigger() {
        let earlier = Instant::now();
        let t0 = earlier + Duration::from_secs(1);
        let mut sb = SmartBeaconing::new(immediate_turn_config());
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);
        assert_eq!(
            sb.beacon_reason(speed(120.0), measured_heading(120.0), earlier,),
            None,
        );
    }

    #[test]
    fn invalid_configurations_are_rejected() -> TestResult {
        let valid = SmartBeaconingParameters {
            low_speed: Speed::from_kmh(5.0)?,
            high_speed: Speed::from_kmh(70.0)?,
            slow_rate_secs: 1800,
            fast_rate_secs: 120,
            turn_slope: 26.0,
            turn_minimum: Heading::new(28.0)?,
            turn_time_secs: 60,
        };
        let candidates = [
            (
                SmartBeaconingParameters {
                    low_speed: Speed::from_kmh(0.0)?,
                    ..valid
                },
                SmartBeaconingConfigError::ZeroLowSpeed,
            ),
            (
                SmartBeaconingParameters {
                    high_speed: Speed::from_kmh(4.0)?,
                    ..valid
                },
                SmartBeaconingConfigError::ReversedSpeedThresholds,
            ),
            (
                SmartBeaconingParameters {
                    slow_rate_secs: 0,
                    ..valid
                },
                SmartBeaconingConfigError::ZeroSlowInterval,
            ),
            (
                SmartBeaconingParameters {
                    fast_rate_secs: 0,
                    ..valid
                },
                SmartBeaconingConfigError::ZeroFastInterval,
            ),
            (
                SmartBeaconingParameters {
                    high_speed: Speed::from_kmh(f64::MAX)?,
                    ..valid
                },
                SmartBeaconingConfigError::IntervalOverflow,
            ),
        ];
        for (candidate, reason) in candidates {
            assert_eq!(
                SmartBeaconingConfig::new(candidate),
                Err(AprsError::InvalidSmartBeaconingConfig(reason))
            );
        }
        let _accepted = SmartBeaconingConfig::new(valid)?;
        Ok(())
    }

    #[test]
    fn a_turn_setting_out_of_range_is_refused_with_the_reason() -> TestResult {
        let valid = SmartBeaconingParameters::from(SmartBeaconingConfig::default());
        let candidates = [
            (
                SmartBeaconingParameters {
                    turn_slope: f64::NAN,
                    ..valid
                },
                SmartBeaconingConfigError::InvalidTurnSlope,
            ),
            (
                SmartBeaconingParameters {
                    turn_slope: f64::INFINITY,
                    ..valid
                },
                SmartBeaconingConfigError::InvalidTurnSlope,
            ),
            (
                SmartBeaconingParameters {
                    turn_slope: -1.0,
                    ..valid
                },
                SmartBeaconingConfigError::InvalidTurnSlope,
            ),
            (
                SmartBeaconingParameters {
                    turn_slope: f64::MAX,
                    ..valid
                },
                SmartBeaconingConfigError::TurnAdjustmentOverflow,
            ),
            (
                SmartBeaconingParameters {
                    turn_minimum: Heading::new(121.0)?,
                    ..valid
                },
                SmartBeaconingConfigError::TurnMinimumTooLarge,
            ),
        ];
        for (candidate, reason) in candidates {
            assert_eq!(
                SmartBeaconingConfig::new(candidate),
                Err(AprsError::InvalidSmartBeaconingConfig(reason))
            );
        }
        let _accepted = SmartBeaconingConfig::new(valid)?;
        Ok(())
    }

    #[test]
    fn turn_time_gates_turn_beacon() {
        let t0 = Instant::now();
        let mut sb = SmartBeaconing::new(SmartBeaconingConfig::default());
        // The turn time is 60 seconds.
        assert!(sb.should_beacon(speed(120.0), measured_heading(0.0), t0));
        sb.beacon_sent_with(speed(120.0), measured_heading(0.0), t0);

        let t5 = t0 + Duration::from_secs(5);
        assert_eq!(
            sb.beacon_reason(speed(120.0), measured_heading(45.0), t5),
            None,
        );

        let t61 = t0 + Duration::from_secs(61);
        assert_eq!(
            sb.beacon_reason(speed(120.0), measured_heading(45.0), t61),
            Some(BeaconReason::Turn),
        );
    }
}
