#![doc = include_str!("../README.md")]

// Only the files in `tests` and the README use them.
#[cfg(test)]
use kenwood_transport as _;
#[cfg(test)]
use kiss_tnc as _;

pub use config::StationConfig;
pub use event::StationEvent;
pub use igate::{IGate, IGateRules, IGateRulesError, NotTransmitted};
pub use station::{AprsStation, PausedStation, StationError};

mod config;
mod engine;
mod event;
mod heard;
mod igate;
mod station;
