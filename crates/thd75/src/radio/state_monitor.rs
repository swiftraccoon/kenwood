//! What the reports of the radio say about its two bands. This does no I/O.
//!
//! [`Radio::monitor`](super::Radio::monitor) uses it. If you read the reports
//! with [`Radio::subscribe`](super::Radio::subscribe) instead, pass each one to
//! [`StateMonitor::apply`]. After [`StateChange::BecameBusy`], read the S-meter
//! once and pass it to [`StateMonitor::apply_smeter`].

use crate::protocol::Response;
use crate::types::{Band, Frequency, OperatingMode, SMeterReading, SquelchLevel};

/// What is known about a band. A value is `None` until it was reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BandState {
    /// Frequency (`FQ`).
    pub frequency: Option<Frequency>,
    /// Mode (`MD`).
    pub mode: Option<OperatingMode>,
    /// Squelch level (`SQ`). No report of it was seen; read it with
    /// [`Radio::get_squelch`](super::Radio::get_squelch).
    pub squelch: Option<SquelchLevel>,
    /// Whether the squelch is open (`BY`).
    pub busy: Option<bool>,
    /// S-meter (`SM`). It is zero while the squelch is closed, and unknown from its
    /// opening to the next value.
    pub s_meter: Option<SMeterReading>,
}

/// What a report changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StateChange {
    /// The frequency.
    Frequency {
        /// The band.
        band: Band,
    },
    /// The mode.
    Mode {
        /// The band.
        band: Band,
    },
    /// The squelch level.
    Squelch {
        /// The band.
        band: Band,
    },
    /// The squelch opened.
    ///
    /// Read the S-meter once now, and not again before the next opening: if it is
    /// read again and again, the radio reports signals that are not there.
    BecameBusy {
        /// The band.
        band: Band,
    },
    /// The squelch closed. The S-meter counts as zero.
    BecameIdle {
        /// The band.
        band: Band,
    },
    /// The S-meter.
    SMeter {
        /// The band.
        band: Band,
    },
}

/// What is known about both bands.
///
/// # Examples
///
/// ```
/// use kenwood_thd75::protocol::Response;
/// use kenwood_thd75::types::{Band, OperatingMode};
/// use kenwood_thd75::{StateChange, StateMonitor};
///
/// let mut monitor = StateMonitor::new();
/// let report = Response::OperatingMode { band: Band::A, mode: OperatingMode::Fm };
/// assert_eq!(monitor.apply(&report), Some(StateChange::Mode { band: Band::A }));
/// assert_eq!(monitor.band(Band::A).mode, Some(OperatingMode::Fm));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateMonitor {
    band_a: BandState,
    band_b: BandState,
}

impl StateMonitor {
    /// Creates a monitor that knows nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            band_a: BandState {
                frequency: None,
                mode: None,
                squelch: None,
                busy: None,
                s_meter: None,
            },
            band_b: BandState {
                frequency: None,
                mode: None,
                squelch: None,
                busy: None,
                s_meter: None,
            },
        }
    }

    /// Returns what is known about a band.
    #[must_use]
    pub const fn band(&self, band: Band) -> &BandState {
        match band {
            Band::A => &self.band_a,
            Band::B => &self.band_b,
        }
    }

    const fn band_mut(&mut self, band: Band) -> &mut BandState {
        match band {
            Band::A => &mut self.band_a,
            Band::B => &mut self.band_b,
        }
    }

    /// Takes in a report and returns what it changed.
    ///
    /// Returns `None` if it says nothing about a band, repeats that the squelch is
    /// open or closed, or reports the S-meter while the squelch is closed. After
    /// reports were lost, start again with a [`new`](Self::new) monitor.
    pub const fn apply(&mut self, response: &Response) -> Option<StateChange> {
        match *response {
            Response::Frequency { band, frequency } => {
                self.band_mut(band).frequency = Some(frequency);
                Some(StateChange::Frequency { band })
            }
            Response::OperatingMode { band, mode } => {
                self.band_mut(band).mode = Some(mode);
                Some(StateChange::Mode { band })
            }
            Response::Squelch { band, level } => {
                self.band_mut(band).squelch = Some(level);
                Some(StateChange::Squelch { band })
            }
            Response::Smeter { band, level } => {
                if matches!(self.band(band).busy, Some(false)) {
                    return None;
                }
                self.band_mut(band).s_meter = Some(level);
                Some(StateChange::SMeter { band })
            }
            Response::Busy { band, busy } => {
                let state = self.band_mut(band);
                match (state.busy, busy) {
                    (Some(true), true) | (Some(false), false) => return None,
                    _ => {}
                }
                state.busy = Some(busy);
                if busy {
                    state.s_meter = None;
                    Some(StateChange::BecameBusy { band })
                } else {
                    state.s_meter = Some(SMeterReading::ZERO);
                    Some(StateChange::BecameIdle { band })
                }
            }
            _ => None,
        }
    }

    /// Takes in the S-meter value that was read after [`StateChange::BecameBusy`].
    ///
    /// It is ignored if the squelch is no longer open.
    pub const fn apply_smeter(&mut self, band: Band, reading: SMeterReading) {
        if matches!(self.band(band).busy, Some(true)) {
            self.band_mut(band).s_meter = Some(reading);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::protocol::Response;
    use crate::types::{Band, Frequency, OperatingMode, RadioModel, SMeterReading, SquelchLevel};

    use super::{StateChange, StateMonitor};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn idle_band_ignores_late_readings_until_the_next_open() -> TestResult {
        let mut monitor = StateMonitor::new();
        let band = Band::B;
        let level = SMeterReading::new(4)?;
        monitor.apply_smeter(band, level);
        assert_eq!(monitor.band(band).s_meter, None);
        let _opened = monitor.apply(&Response::Busy { band, busy: true });
        let _closed = monitor.apply(&Response::Busy { band, busy: false });
        assert_eq!(monitor.apply(&Response::Smeter { band, level }), None);
        monitor.apply_smeter(band, level);
        assert_eq!(monitor.band(band).s_meter, Some(SMeterReading::ZERO));
        let _reopened = monitor.apply(&Response::Busy { band, busy: true });
        assert_eq!(monitor.band(band).s_meter, None);
        monitor.apply_smeter(band, level);
        assert_eq!(monitor.band(band).s_meter, Some(level));
        Ok(())
    }

    #[test]
    fn busy_open_requests_smeter_and_close_zeroes_it() -> TestResult {
        let mut monitor = StateMonitor::new();

        let change = monitor.apply(&Response::Busy {
            band: Band::A,
            busy: true,
        });
        assert_eq!(change, Some(StateChange::BecameBusy { band: Band::A }));
        assert_eq!(monitor.band(Band::A).busy, Some(true));

        // The S-meter is read once after the squelch opened.
        monitor.apply_smeter(Band::A, SMeterReading::new(4)?);
        assert_eq!(monitor.band(Band::A).s_meter, Some(SMeterReading::new(4)?));

        let change = monitor.apply(&Response::Busy {
            band: Band::A,
            busy: false,
        });
        assert_eq!(change, Some(StateChange::BecameIdle { band: Band::A }));
        assert_eq!(monitor.band(Band::A).busy, Some(false));
        assert_eq!(
            monitor.band(Band::A).s_meter,
            Some(SMeterReading::ZERO),
            "a closed squelch means a zero meter, no SM poll"
        );
        Ok(())
    }

    #[test]
    fn repeated_busy_state_does_not_report_a_second_transition() -> TestResult {
        let mut monitor = StateMonitor::new();

        assert_eq!(
            monitor.apply(&Response::Busy {
                band: Band::A,
                busy: true,
            }),
            Some(StateChange::BecameBusy { band: Band::A })
        );
        monitor.apply_smeter(Band::A, SMeterReading::new(4)?);
        assert_eq!(
            monitor.apply(&Response::Busy {
                band: Band::A,
                busy: true,
            }),
            None,
            "a repeated open-squelch push must not request another SM read"
        );
        assert_eq!(
            monitor.band(Band::A).s_meter,
            Some(SMeterReading::new(4)?),
            "a repeated busy push must preserve the serviced meter reading"
        );

        assert_eq!(
            monitor.apply(&Response::Busy {
                band: Band::A,
                busy: false,
            }),
            Some(StateChange::BecameIdle { band: Band::A })
        );
        assert_eq!(
            monitor.apply(&Response::Busy {
                band: Band::A,
                busy: false,
            }),
            None,
            "a repeated closed-squelch push must not report another transition"
        );
        assert_eq!(monitor.band(Band::A).s_meter, Some(SMeterReading::ZERO));
        Ok(())
    }

    #[test]
    fn pushed_frequency_mode_and_squelch_fold_into_the_snapshot() -> TestResult {
        let mut monitor = StateMonitor::new();

        let change = monitor.apply(&Response::Frequency {
            band: Band::B,
            frequency: Frequency::new(145_240_000),
        });
        assert_eq!(change, Some(StateChange::Frequency { band: Band::B }));
        assert_eq!(
            monitor.band(Band::B).frequency,
            Some(Frequency::new(145_240_000))
        );

        let change = monitor.apply(&Response::OperatingMode {
            band: Band::B,
            mode: OperatingMode::Fm,
        });
        assert_eq!(change, Some(StateChange::Mode { band: Band::B }));
        assert_eq!(monitor.band(Band::B).mode, Some(OperatingMode::Fm));

        let change = monitor.apply(&Response::Squelch {
            band: Band::B,
            level: SquelchLevel::new(3)?,
        });
        assert_eq!(change, Some(StateChange::Squelch { band: Band::B }));
        assert_eq!(monitor.band(Band::B).squelch, Some(SquelchLevel::new(3)?));

        // The reports of Band B do not change Band A.
        assert_eq!(monitor.band(Band::A).frequency, None);
        Ok(())
    }

    #[test]
    fn pushed_smeter_folds_and_unrelated_responses_are_ignored() -> TestResult {
        let mut monitor = StateMonitor::new();

        let change = monitor.apply(&Response::Smeter {
            band: Band::A,
            level: SMeterReading::new(2)?,
        });
        assert_eq!(change, Some(StateChange::SMeter { band: Band::A }));
        assert_eq!(monitor.band(Band::A).s_meter, Some(SMeterReading::new(2)?));

        let change = monitor.apply(&Response::RadioId {
            model: RadioModel::ThD75,
        });
        assert_eq!(change, None, "non-state responses fold to nothing");
        Ok(())
    }
}
