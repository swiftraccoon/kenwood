// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Messages and exit codes of commands that open no connection.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use checked_newtype as _;
use chrono as _;
use clap as _;
use dmr_rewind as _;
use dmr_rewind_core as _;
use pulsar as _;
use recorder_core as _;
use serde as _;
use serde_json as _;
use thiserror as _;
use tokio as _;
use toml as _;
use tracing as _;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CONFIGURATION: &str = r#"
max_capture_records_per_call = 100

[[master]]
name = "example"
host = "master.example"
dmr_id = 3101234
password_env = "PULSAR_TEST_PASSWORD"
talkgroups = [91]
"#;

/// `pulsar check` in a directory that has the configuration.
fn check(directory: &tempfile::TempDir) -> TestResult<Command> {
    std::fs::write(directory.path().join("pulsar.toml"), CONFIGURATION)?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_pulsar"));
    let _command = command
        .current_dir(directory.path())
        .env_remove("RUST_LOG")
        .env("PULSAR_TEST_PASSWORD", "invented")
        .arg("check");
    Ok(command)
}

#[test]
fn a_valid_configuration_is_described_on_stdout() -> TestResult {
    let output = check(&tempfile::tempdir()?)?.output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let report = String::from_utf8(output.stdout)?;
    assert!(
        report.starts_with("valid: 1 master connection(s), 1 subscription(s), "),
        "{report}"
    );
    Ok(())
}

#[test]
fn a_failed_command_prints_one_error() -> TestResult {
    let directory = tempfile::tempdir()?;
    std::fs::write(
        directory.path().join("empty.toml"),
        "max_capture_records_per_call = 100\nmaster = []",
    )?;
    for (configuration, message) in [
        ("missing.toml", "read missing.toml: "),
        ("empty.toml", "empty.toml: no [[master]] connections"),
    ] {
        let output = check(&directory)?
            .args(["--config", configuration])
            .output()?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(error.starts_with(message), "{error}");
    }

    let output = check(&directory)?
        .env_remove("PULSAR_TEST_PASSWORD")
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("master example: "), "{error}");

    let output = check(&directory)?.stdout(closed_pipe()?).output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    let output = check(&tempfile::tempdir()?)?
        .args(["--configuration", "pulsar.toml"])
        .output()?;
    let _message = final_error(&output, Exit::Usage)?;
    Ok(())
}
