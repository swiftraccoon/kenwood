//! The library `kenwood-tmd750` against the radio's own firmware.
//!
//! Every test switches on a factory-new
//! [`EmulatedRadio`](tmd750_emu::radio::EmulatedRadio), lets the library work
//! on it, and compares that with what the firmware answers and stores. The
//! tests in [`checks`] also run with a connected radio, in the suite `hardware`
//! of `kenwood-tmd750`.
//!
//! Supply one image per run. The tests check its header before starting.
//! Use a 1.02 release or its deck image, or a standalone 1.03 deck image.
//! The files can be raw or gzip-compressed.
//!
//! ```text
//! TMD750_V102_RELEASE=release.bin.gz cargo test --release -p tmd750-emu \
//!     --features unicorn --test radio_firmware -- --ignored
//! TMD750_V103_DECK=deck.bin cargo test --release -p tmd750-emu \
//!     --features unicorn --test radio_firmware -- --ignored
//! ```

use checked_newtype as _;
use durable_file as _;
use flate2 as _;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use rustix as _;
use serde as _;
use serde_json as _;
use thiserror as _;
use tmd750_panel as _;
use unicorn_engine as _;

mod aprs_lists;
mod aprs_settings;
mod bluetooth;
mod channels;
#[path = "../../../tmd750/tests/checks/mod.rs"]
mod checks;
mod commands;
mod dstar;
mod dstar_lists;
mod engine;
mod kiss;
mod lists;
mod losses;
mod modes;
mod one_call;
mod output;
mod packets;
mod random;
mod records;
mod sessions;
mod settings;
mod silence;
mod support;
mod tm_d750;
mod tuning;
mod two_ports;
