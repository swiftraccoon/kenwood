//! The clients of an endpoint, and how many packets each of them gets.

pub(crate) use handle::ClientHandle;
pub use pool::ClientSnapshot;
pub(crate) use pool::{ClientPool, UnhealthyOutcome};
pub use rate::{FrameRate, FrameRateError};

mod handle;
mod pool;
mod rate;
