//! What a TM-D750 has to do with this library, whatever it is connected with.
//!
//! The suite `hardware` runs these checks with a connected radio, and the
//! suites `radio_firmware_*` of `tmd750-emu` with the radio's firmware in an
//! emulator. A check says in its documentation what the radio must hold before.
//! It leaves the radio changed: the caller puts everything back.
//!
//! Nothing here transmits.

use std::fmt::{Debug, Display};

pub(crate) mod commands;
pub(crate) mod dstar;
pub(crate) mod lists;
pub(crate) mod losses;
pub(crate) mod one_call;
pub(crate) mod person;
pub(crate) mod person_calls;
pub(crate) mod person_card;
pub(crate) mod person_display;
pub(crate) mod person_keys;
pub(crate) mod person_modes;
pub(crate) mod person_parts;
pub(crate) mod person_steps;
pub(crate) mod person_voice;
pub(crate) mod programs;
pub(crate) mod random;
pub(crate) mod records;
pub(crate) mod rounds;
pub(crate) mod steps;
pub(crate) mod tasks;
pub(crate) mod tuning;
pub(crate) mod values;

/// Why a check could not go on.
pub(crate) type Failure = Box<dyn std::error::Error + Send + Sync>;
/// What a check returns.
pub(crate) type TestResult = Result<(), Failure>;

/// What the checks found. They go through all their cases, so that one run
/// shows every difference.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    checks: usize,
    differences: Vec<String>,
}

impl Findings {
    /// Check a condition.
    pub(crate) fn holds(&mut self, condition: bool, what: impl Display) {
        self.checks += 1;
        if !condition {
            self.differences.push(what.to_string());
        }
    }

    /// Check that a call succeeds, and take its result.
    pub(crate) fn value<T, E: Display>(
        &mut self,
        what: impl Display,
        result: Result<T, E>,
    ) -> Option<T> {
        self.checks += 1;
        result
            .inspect_err(|error| self.differences.push(format!("{what}: {error}")))
            .ok()
    }

    /// Check that a call succeeds with this result.
    pub(crate) fn equal<T: PartialEq + Debug, E: Display>(
        &mut self,
        what: impl Display,
        result: Result<T, E>,
        expected: &T,
    ) {
        if let Some(value) = self.value(&what, result)
            && value != *expected
        {
            self.differences
                .push(format!("{what}: {value:?} instead of {expected:?}"));
        }
    }

    /// Check that something is refused.
    pub(crate) fn refused<T: Debug, E>(&mut self, what: impl Display, result: Result<T, E>) {
        self.checks += 1;
        if let Ok(value) = result {
            self.differences
                .push(format!("{what}: {value:?} instead of a refusal"));
        }
    }

    /// Fail when there are differences, or when nothing was checked.
    pub(crate) fn conclude(self) -> TestResult {
        assert!(
            self.differences.is_empty(),
            "{} of {} checks differ:\n{}",
            self.differences.len(),
            self.checks,
            self.differences.join("\n")
        );
        if self.checks == 0 {
            return Err("nothing was checked".into());
        }
        println!("{} checks passed", self.checks);
        Ok(())
    }
}
