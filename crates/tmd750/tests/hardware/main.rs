//! What a connected TM-D750 has to do with this library.
//!
//! No test runs without being asked to. `TMD750_PORT` names a USB port of the
//! radio, the one of its operation panel or the one of its main unit. With
//! `--features bluetooth` it can be the address of a paired radio instead. The
//! tests in `reading` change nothing:
//!
//! ```text
//! TMD750_PORT=<port> cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture reading
//! ```
//!
//! The others change nearly everything, and put it back. `TMD750_BACKUPS` names
//! a folder for what the radio held before. The files in it have the passwords
//! of the Wi-Fi networks as plain text:
//!
//! ```text
//! TMD750_PORT=<port> TMD750_BACKUPS=<folder> cargo test -p kenwood-tmd750 \
//!     --test hardware -- --ignored --nocapture
//! ```
//!
//! They take turns, and need no hand at the radio. Turn both volume knobs down
//! first: the squelch is open at times. When one of them could not put the
//! radio back, it says so and names the file for
//! [`TmD750::restore_with`](kenwood_tmd750::TmD750::restore_with).
//!
//! TX Inhibit (Menu 110) is on meanwhile, so the radio does not transmit. Only
//! the test in `transmitting` turns it off, when `TMD750_TRANSMIT` names a
//! frequency in MHz.

use ax25_codec as _;
use checked_newtype as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

#[path = "../checks/mod.rs"]
mod checks;
mod commands;
mod losses;
mod reading;
mod settings;
mod support;
mod tasks;
mod transmitting;
