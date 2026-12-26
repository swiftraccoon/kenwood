#![doc = include_str!("../README.md")]

#[cfg(all(test, not(any(feature = "env-file", feature = "logging"))))]
use tempfile as _;

pub mod accessibility;
#[cfg(feature = "clap")]
mod arguments;
mod console;
mod exit;
mod layout;
#[cfg(feature = "logging")]
pub mod logging;
pub mod testing;
mod timestamp;
#[cfg(feature = "env-file")]
pub mod variables;

#[cfg(feature = "clap")]
pub use arguments::{explain, parse, run};
pub use console::{OutputError, Settings, Stream, check, configure, emit, replay};
pub use exit::{Exit, Signal, finish};
pub use layout::Layout;
pub use timestamp::{OffsetError, Timestamp, UtcOffset};
