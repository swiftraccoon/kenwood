//! The link over connections that stop, fail and end.

use checked_newtype as _;
use thiserror as _;
use tracing as _;

mod dropped;
mod errors;
mod line;
mod received;

type TestResult = Result<(), Box<dyn std::error::Error>>;
