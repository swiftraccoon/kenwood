#![doc = include_str!("../README.md")]

// Only the program uses these.
use cpal as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use mbelib_rs as _;
use mmdvm as _;
use rustyline as _;
use tokio as _;
#[cfg(test)]
use {kenwood_transport as _, tempfile as _};

pub mod output;
pub mod parser;
