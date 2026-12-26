// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

#![doc = include_str!("../README.md")]

pub use error::ShellError;
pub use mmdvm_core as core;
#[cfg(feature = "runtime")]
pub use tokio_shell::{
    AsyncModem, ConfigurationError, ConfigurationProfile, DstarConfiguration, Event, ModemShutdown,
    ShutdownFailure, ShutdownSummary, SignalLevel, SignalLevels, TxDelay,
};
pub use transport::Transport;

#[cfg(all(test, not(any(feature = "dstar", feature = "probe"))))]
use kenwood_transport as _;

#[cfg(not(feature = "runtime"))]
use checked_newtype as _;
#[cfg(not(any(feature = "runtime", feature = "probe")))]
use tracing as _;

#[cfg(feature = "dstar")]
pub mod dstar;
mod error;
#[cfg(feature = "probe")]
pub mod probe;
#[cfg(feature = "runtime")]
mod tokio_shell;
mod transport;
