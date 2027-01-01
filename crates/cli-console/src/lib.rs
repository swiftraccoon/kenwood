#![doc = include_str!("../README.md")]

#[cfg(all(
    test,
    not(any(feature = "prompt", feature = "runtime", feature = "signals"))
))]
use tokio as _;

pub mod accessibility;
#[cfg(feature = "clap")]
mod arguments;
mod console;
mod exit;
mod layout;
#[cfg(feature = "logging")]
pub mod logging;
#[cfg(feature = "prompt")]
pub mod prompt;
#[cfg(feature = "runtime")]
pub mod runtime;
#[cfg(feature = "signals")]
pub mod signals;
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
