//! The library `kenwood-tmd750` against the radio's own firmware.
//!
//! Every test switches on a factory-new
//! [`EmulatedRadio`](tmd750_emu::radio::EmulatedRadio), lets the library work
//! on it, and compares that with what the firmware answers and stores.
//!
//! The firmware is not part of this repository. The environment variable
//! `TMD750_V102_RELEASE` names the file of a decrypted 1.02 release, raw or
//! gzip-compressed:
//!
//! ```text
//! TMD750_V102_RELEASE=release.bin.gz cargo test --release -p tmd750-emu \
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

mod channels;
mod commands;
mod kiss;
mod lists;
mod output;
mod packets;
mod sessions;
mod settings;
mod support;
mod usb_radio;
mod values;
