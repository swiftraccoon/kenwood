// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Ctrl-C and SIGTERM end the recorder and save the call that is open.
//!
//! The test runs the program on Unix. Windows has no SIGTERM.

#[cfg(unix)]
mod recorder;

// The library and the program use these packages.
use checked_newtype as _;
use chrono as _;
use clap as _;
#[cfg(not(unix))]
use cli_console as _;
use dmr_rewind as _;
#[cfg(not(unix))]
use dmr_rewind_core as _;
use pulsar as _;
use recorder_core as _;
use serde as _;
#[cfg(not(unix))]
use serde_json as _;
#[cfg(not(unix))]
use tempfile as _;
use thiserror as _;
use tokio as _;
use toml as _;
use tracing as _;
