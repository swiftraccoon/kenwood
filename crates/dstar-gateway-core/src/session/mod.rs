//! Sessions that do no I/O and read no clock.
//!
//! [`client`] has the session of a station with a reflector, [`server`] that of
//! a reflector with one of its stations. A shell drives a client session
//! through the [`Driver`] trait.

pub use driver::{Driver, Transmit, is_datagram_error};

pub mod client;
pub mod server;

mod driver;
#[cfg(test)]
mod fixtures;
mod stream;
