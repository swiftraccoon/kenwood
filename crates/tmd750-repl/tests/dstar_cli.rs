//! `dstar` on the command line: its help, and what is refused before a port is
//! opened or a file is made.
//!
//! Every run that could go further names a port that does not exist, and none
//! goes on over Bluetooth, so that no test reaches a radio of this computer.

use clap as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_schema as _;
use kenwood_tmd750 as _;
use kenwood_transport as _;
use mmdvm as _;
#[cfg(unix)]
use nix as _;
#[cfg(unix)]
use rustix as _;
use rustyline as _;
use serde as _;
use serde_json as _;
use thiserror as _;
use time as _;
use tokio as _;

use std::process::{Command, Output};

use cli_console::Exit;
use cli_console::testing::final_error;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Run the program in an empty directory, and check that it left nothing there.
fn run(arguments: &[&str]) -> TestResult<Output> {
    let directory = tempfile::tempdir()?;
    let output = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args(arguments)
        .output()?;
    let files = std::fs::read_dir(directory.path())?.count();
    assert_eq!(files, 0, "{arguments:?} made a file: {output:?}");
    Ok(output)
}

/// The text of the error that ended the program, on one line.
fn refusal(arguments: &[&str], exit: Exit) -> TestResult<String> {
    let error = final_error(&run(arguments)?, exit)?;
    Ok(error.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[test]
fn the_help_needs_no_radio() -> TestResult {
    for arguments in [
        &["dstar", "--help"][..],
        &["dstar", "start", "--help"],
        &["dstar", "probe", "--help"],
        &["dstar start --help"],
    ] {
        let output = run(arguments)?;
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        let text = String::from_utf8(output.stdout)?;
        assert!(
            text.contains("both USB ports"),
            "{arguments:?} says what has to be connected: {text}"
        );
        for line in text.lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }
    Ok(())
}

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    for (words, reason) in [
        (&["start"][..], "CALLSIGN"),
        (&["start", "INVALIDCALLSIGN"], "1 to 7 letters and digits"),
        (&["start", "N0CALL", "REF030!"], "such as REF030C"),
        (&["start", "N0CALL", "DCS001A"], "--address HOST"),
        (&["probe", "N0CALL"], "unexpected argument"),
        (&["stop"], "unrecognized subcommand"),
    ] {
        let arguments = [&["--port", "/not/a/radio", "dstar"], words].concat();
        let error = refusal(&arguments, Exit::Usage)?;
        assert!(error.contains(reason), "{words:?}: {error}");
    }
    Ok(())
}

#[test]
fn another_helper_and_another_speed_are_refused() -> TestResult {
    let helper = ["--bluetooth", "--bluetooth-helper", "/not/a/helper"];
    let speed = ["--port", "/not/a/radio", "--baud", "19200"];
    for command in [&["dstar", "probe"][..], &["dstar", "start", "N0CALL"]] {
        let error = refusal(&[&helper, command].concat(), Exit::Failure)?;
        assert!(error.contains("leave --bluetooth-helper out"), "{error}");
        let error = refusal(&[&speed, command].concat(), Exit::Failure)?;
        assert!(error.contains("9600 baud only"), "{error}");
    }
    Ok(())
}

#[test]
fn a_port_without_a_radio_is_refused_before_a_link_or_a_file() -> TestResult {
    for command in [
        &["dstar", "probe"][..],
        &["dstar", "start", "N0CALL"],
        &["dstar", "start", "N0CALL", "REF030C"],
    ] {
        let arguments = [&["--port", "/not/a/radio"], command].concat();
        let output = run(&arguments)?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(error.contains("/not/a/radio"), "{command:?}: {error}");
    }
    Ok(())
}
