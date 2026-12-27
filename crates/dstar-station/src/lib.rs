#![doc = include_str!("../README.md")]

pub use config::{StationCallsign, StationCallsignError, StationConfig};
pub use event::{Destination, DialedCommand, LinkLoss, LinkState, Speaker, StationEvent};
pub use reflector::{Reflector, ReflectorAddress, ReflectorNameError};
pub use station::{DstarStation, NotLinked, StationError};

mod calls;
mod config;
mod event;
mod modem;
mod reflector;
mod station;
mod task;

// Only the files in `tests` use it.
#[cfg(test)]
use dstar_gateway_server as _;
