#![doc = include_str!("../README.md")]
#![no_std]

extern crate alloc;

// The library test target includes the integration suites' dev-dependency.
#[cfg(test)]
use proptest as _;

pub use command::{FEND, FESC, KissCommand, KissPort, TFEND, TFESC};
pub use decoder::KissDecoder;
pub use error::KissError;
pub use frame::KissFrame;

mod command;
mod decoder;
mod error;
mod frame;
