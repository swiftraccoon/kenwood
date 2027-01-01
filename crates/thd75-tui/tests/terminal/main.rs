//! After the program has ended, the terminal is as it was before.
//!
//! The tests run the program in pseudo-terminals, which are not on any screen.
//! Windows has none of this kind.

#[cfg(unix)]
mod ending;
#[cfg(unix)]
mod pseudo_terminal;

// The program uses these packages.
use aprs as _;
use aprs_station as _;
use ax25_codec as _;
use clap as _;
use crossterm as _;
use durable_file as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use nmea_codec as _;
use ratatui as _;
use tokio as _;
use tracing as _;
#[cfg(not(unix))]
use {cli_console as _, kenwood_thd75 as _, tempfile as _};
