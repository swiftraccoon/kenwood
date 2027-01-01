//! Messages and exit codes of commands that end before the dashboard starts.
//!
//! None of them opens a terminal or a radio.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use aprs as _;
use aprs_station as _;
use ax25_codec as _;
use clap as _;
use crossterm as _;
use durable_file as _;
use kenwood_schema as _;
use kenwood_thd75 as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use nmea_codec as _;
use ratatui as _;
#[cfg(unix)]
use rustix as _;
use tokio as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    for arguments in [["--bend", "A"], ["--baud", "0"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_thd75-tui"))
            .args(arguments)
            .output()?;
        let _message = final_error(&output, Exit::Usage)?;
    }
    Ok(())
}

#[test]
fn help_that_nobody_reads_is_a_failure_and_no_panic() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-tui"))
        .arg("--help")
        .stdout(closed_pipe()?)
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}

#[test]
fn a_failure_is_printed_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-tui"))
        .current_dir(directory.path())
        .env_remove("RUST_LOG")
        .args(["--offline", "missing.bin"])
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("cannot read missing.bin: "), "{error}");
    assert_eq!(error.matches("missing.bin").count(), 1, "{error}");
    assert_eq!(error.lines().count(), 1, "{error}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_requested_log_is_a_new_file_in_the_home_directory() -> TestResult {
    let home = tempfile::tempdir()?;
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-tui"))
        .current_dir(home.path())
        .env("HOME", home.path())
        .env_remove("XDG_STATE_HOME")
        .env("RUST_LOG", "debug")
        .args(["--offline", "missing.bin"])
        .output()?;
    let text = String::from_utf8(output.stderr)?;
    let path = text
        .lines()
        .find_map(|line| line.strip_prefix("Log file: "))
        .ok_or("no announcement")?;
    let path = std::path::Path::new(path);
    assert!(path.starts_with(home.path()), "{text}");
    assert!(path.is_file(), "{text}");
    Ok(())
}
