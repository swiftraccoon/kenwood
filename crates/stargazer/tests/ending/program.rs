// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The program as a process, and what the servers of the tests receive.

use std::io;
use std::path::Path;
use std::process::Command;

use cli_console::Signal;

/// The signals that end the program.
pub(crate) const SIGNALS: [Signal; 2] = [Signal::Interrupt, Signal::Terminate];

/// The program with these arguments, which works in `directory`.
pub(crate) fn stargazer(directory: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_stargazer"));
    let _command = command
        .current_dir(directory)
        .env_remove("RUST_LOG")
        .args(arguments);
    command
}

/// What a socket has, or `None` if nothing has come.
pub(crate) fn if_ready<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error),
    }
}
