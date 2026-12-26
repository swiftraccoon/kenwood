// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Writes the Swift code of this crate, with the `UniFFI` version that the
//! crate itself uses. The build script of the app runs it.

use aprs as _;
use checked_newtype as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
#[cfg(test)]
use kenwood_thd75 as _;
use lodestar_core as _;
use mbelib_rs as _;
use mmdvm_core as _;
use nmea_codec as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use tracing_subscriber as _;

fn main() {
    uniffi::uniffi_bindgen_main();
}
