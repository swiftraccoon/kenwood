// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Ctrl-C and SIGTERM end the recorder and the survey, whatever they are doing.
//!
//! The tests run the program on Unix. Windows has neither SIGTERM nor the
//! recorder.

#[cfg(unix)]
mod program;
#[cfg(unix)]
mod recorder;
#[cfg(unix)]
mod survey;

// The library and the program use these packages.
use aprs as _;
use checked_newtype as _;
use chrono as _;
use clap as _;
#[cfg(not(unix))]
use cli_console as _;
use dstar_gateway as _;
#[cfg(not(unix))]
use dstar_gateway_core as _;
use durable_file as _;
use mbelib_rs as _;
use recorder_core as _;
use reqwest as _;
use serde as _;
#[cfg(not(unix))]
use serde_json as _;
use stargazer as _;
#[cfg(not(unix))]
use tempfile as _;
use thiserror as _;
use tokio as _;
use toml as _;
use tracing as _;

#[cfg(unix)]
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
