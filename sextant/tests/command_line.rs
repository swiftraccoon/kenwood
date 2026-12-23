// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Runs the program with command lines that open no window.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use aprs as _;
use clap as _;
use cpal as _;
use dirs_next as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use durable_file as _;
use eframe as _;
use egui as _;
use hound as _;
use mbelib_rs as _;
use nmea_codec as _;
use ringbuf as _;
use rubato as _;
use time as _;
use tokio as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    for arguments in [["--bundel", "Sextant.app"], ["--help=all", "now"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_sextant"))
            .args(arguments)
            .output()?;
        let _message = final_error(&output, Exit::Usage)?;
    }
    Ok(())
}

#[test]
fn help_that_nobody_reads_is_a_failure_and_no_panic() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_sextant"))
        .arg("--help")
        .stdout(closed_pipe()?)
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}

#[test]
fn a_bundle_has_the_program_and_its_description() -> TestResult {
    let directory = tempfile::tempdir()?;
    let bundle = directory.path().join("Sextant.app");
    let output = Command::new(env!("CARGO_BIN_EXE_sextant"))
        .arg("--bundle")
        .arg(&bundle)
        .output()?;
    let program = bundle.join("Contents/MacOS/sextant");
    if cfg!(target_os = "macos") {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout)?,
            format!("Created {}\n", bundle.display()),
            "the message"
        );
        assert_eq!(
            std::fs::metadata(program)?.len(),
            std::fs::metadata(env!("CARGO_BIN_EXE_sextant"))?.len(),
            "a copy of the program"
        );
        let description = std::fs::read_to_string(bundle.join("Contents/Info.plist"))?;
        assert!(
            description.contains("NSMicrophoneUsageDescription"),
            "{description}"
        );
    } else {
        let error = final_error(&output, Exit::Failure)?;
        assert_eq!(error, "--bundle requires macOS", "other systems");
        assert!(!program.exists(), "nothing is created");
    }
    Ok(())
}
