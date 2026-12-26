// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

#![doc = include_str!("../README.md")]

// These packages do their work in the program.
use clap as _;
use cli_console as _;

pub mod capture;
pub mod config;
pub mod session;
pub mod writer;
