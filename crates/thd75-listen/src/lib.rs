#![doc = include_str!("../README.md")]

// Only the program uses these.
use cpal as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use kenwood_transport as _;
use mbelib_rs as _;
use mmdvm as _;
use mmdvm_core as _;
#[cfg(test)]
use tempfile as _;
use tokio as _;

pub mod output;
pub mod parser;
