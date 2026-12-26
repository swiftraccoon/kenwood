// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

#![doc = include_str!("../README.md")]

// The program uses these packages.
use clap as _;
use cli_console as _;

pub use http::FetchError;

pub mod audio;
pub mod capture;
pub mod config;
pub mod control;
pub mod dvrec;
pub mod features;
pub mod harvest;
mod http;
pub mod session;
pub mod survey;
pub mod wav;
pub mod writer;
