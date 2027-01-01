//! The library `kenwood-tmd750` against the radio's own firmware.
//!
//! Every test switches on a factory-new
//! [`EmulatedRadio`](tmd750_emu::radio::EmulatedRadio), lets the library work
//! on it, and compares that with what the firmware answers and stores. The
//! tests in [`checks`](crate::checks) also run with a connected radio, in the
//! suite `hardware` of `kenwood-tmd750`.
//!
//! `radio_firmware_v102` and `radio_firmware_v103` run the same tests, each
//! with its firmware: a release of 1.02 or its deck image, and a deck image of
//! 1.03. The files can be raw or gzip-compressed. Both versions, then a single
//! test with one of them:
//!
//! ```text
//! export TMD750_V102_RELEASE=release.bin.gz TMD750_V103_DECK=deck.bin
//! cargo test --release -p tmd750-emu --features unicorn \
//!     --test 'radio_firmware_*' --no-fail-fast -- --ignored
//! cargo test --release -p tmd750-emu --features unicorn \
//!     --test radio_firmware_v103 -- --ignored --nocapture the_dial_tunes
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
mod card;
mod channels;
mod commands;
mod dstar;
mod dstar_data;
mod dstar_lists;
mod engine;
mod hidden_band;
mod keys;
mod kiss;
mod lists;
mod losses;
mod modes;
mod on_the_air;
mod one_call;
mod output;
mod packets;
mod person;
mod ptt;
mod random;
mod records;
mod sessions;
mod settings;
mod silence;
mod support;
mod tm_d750;
mod tuning;
mod two_ports;
