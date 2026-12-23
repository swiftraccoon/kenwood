// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Messages and exit codes of commands that use neither the network nor a
//! running recorder.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use aprs as _;
use checked_newtype as _;
use chrono as _;
use clap as _;
use dstar_gateway as _;
use dstar_gateway_core as _;
use durable_file as _;
use mbelib_rs as _;
use recorder_core as _;
use reqwest as _;
use serde as _;
use serde_json as _;
use stargazer as _;
use thiserror as _;
#[cfg(not(unix))]
use tokio as _;
#[cfg(not(unix))]
use toml as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Run the program in an empty directory without a filter for its events.
fn stargazer(directory: &tempfile::TempDir, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_stargazer"));
    let _command = command
        .current_dir(directory.path())
        .env_remove("RUST_LOG")
        .args(arguments);
    command
}

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    let directory = tempfile::tempdir()?;
    let output = stargazer(&directory, &["report", "--windows", "24"]).output()?;
    let _message = final_error(&output, Exit::Usage)?;
    Ok(())
}

#[test]
fn a_failed_command_prints_one_error() -> TestResult {
    let directory = tempfile::tempdir()?;
    let control_error = if cfg!(unix) {
        "read stargazer.toml: "
    } else {
        "ctl needs Unix sockets, which this system does not have"
    };
    for (arguments, message) in [
        (
            &["features", "missing.ambe", "out.f32"][..],
            "missing.ambe: ",
        ),
        (
            &["survey", "--once"],
            "give your callsign with --operator, or: read stargazer.toml: ",
        ),
        (&["import-dvrec"], "cannot import from recordings: "),
        (&["ctl", "status"], control_error),
    ] {
        let output = stargazer(&directory, arguments).output()?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(error.starts_with(message), "{error}");
        assert_eq!(error.lines().count(), 1, "{error}");
    }
    let files = std::fs::read_dir(directory.path())?.count();
    assert_eq!(files, 0, "a failed command creates nothing");

    std::fs::write(directory.path().join("stargazer.toml"), "callsign = \"")?;
    let output = stargazer(&directory, &["survey", "--once"]).output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(
        error.starts_with(
            "give your callsign with --operator, or: stargazer.toml: TOML parse error at line 1, "
        ),
        "{error}"
    );
    assert!(!error.ends_with('\n'), "{error:?}");
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_control_command_prints_the_answer_and_fails_if_it_is_a_refusal() -> TestResult {
    use stargazer::control::{CommandRequest, Coordinator, DISABLED_FILE, SOCKET_FILE};

    let directory = tempfile::tempdir()?;
    let archive = directory.path().join("archive");
    std::fs::create_dir(&archive)?;
    // The recorder makes no link to a disabled target.
    std::fs::write(archive.join(DISABLED_FILE), "XRF001-C\n")?;
    let settings = directory.path().join("stargazer.toml");
    std::fs::write(
        &settings,
        format!(
            r#"
callsign = "N0CALL"
max_capture_seconds = 60
max_concurrent_captures = 4
recordings_dir = {}

[[record]]
reflector = "XRF001"
protocol = "dextra"
host = "reflector.example"
modules = ["C"]
"#,
            toml::Value::String(archive.to_string_lossy().into_owned())
        ),
    )?;
    let writer = std::sync::Arc::new(stargazer::writer::Writer::new(archive.clone(), false));
    let config = stargazer::config::Config::load(&settings)?;
    let mut coordinator = Coordinator::new(config, settings, writer)?;
    let listener = tokio::net::UnixListener::bind(archive.join(SOCKET_FILE))?;
    let (sender, mut requests) = tokio::sync::mpsc::channel(1);
    let server = tokio::spawn(stargazer::control::serve_socket(listener, sender));
    let recorder = tokio::spawn(async move {
        while let Some(CommandRequest { command, reply }) = requests.recv().await {
            let _sent = reply.send(coordinator.handle(command).await.answer);
        }
    });

    let answered = stargazer(&directory, &["ctl", "status"]).output()?;
    assert!(answered.status.success(), "{answered:?}");
    assert_eq!(
        String::from_utf8(answered.stdout)?,
        "XRF001-C disabled\n",
        "the answer is printed as it is"
    );
    let refused = stargazer(&directory, &["ctl", "disable", "REF030-C"]).output()?;
    assert_eq!(
        final_error(&refused, Exit::Failure)?,
        "the recorder has no target REF030-C; `stargazer ctl status` lists its targets",
        "the words of the recorder"
    );
    assert!(refused.stdout.is_empty(), "{refused:?}");

    recorder.abort();
    server.await??;
    let unanswered = stargazer(&directory, &["ctl", "status"]).output()?;
    let error = final_error(&unanswered, Exit::Failure)?;
    assert!(
        error.starts_with("no answer from a recorder at "),
        "{error}"
    );
    Ok(())
}

#[test]
fn events_go_to_stderr_and_the_environment_selects_them() -> TestResult {
    let directory = tempfile::tempdir()?;
    std::fs::create_dir(directory.path().join("recordings"))?;
    let harvest = ["harvest", "--operator", "N0CALL", "--dry-run"];
    let event = "there must be a directory of a REF reflector";

    let output = stargazer(&directory, &harvest).output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8(output.stderr)?.contains(event),
        "no event"
    );

    let output = stargazer(&directory, &harvest)
        .env("RUST_LOG", "off")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    Ok(())
}

#[test]
fn a_report_that_nobody_reads_is_a_failure_and_no_panic() -> TestResult {
    let directory = tempfile::tempdir()?;
    let output = stargazer(&directory, &["report"]).output()?;
    assert!(output.status.success(), "{output:?}");
    let report = String::from_utf8(output.stdout)?;
    assert!(report.starts_with("DPLUS voice activity: "), "{report}");

    let output = stargazer(&directory, &["report"])
        .stdout(closed_pipe()?)
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}
