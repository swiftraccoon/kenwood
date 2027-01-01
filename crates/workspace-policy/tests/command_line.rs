//! Messages and exit codes of the program.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use clap as _;
use toml as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn policy(arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_workspace-policy"));
    let _command = command.args(arguments);
    command
}

#[test]
fn a_wrong_command_line_ends_with_the_usage_code() -> TestResult {
    for arguments in [
        &["chekc"][..],
        &["check", "--root"],
        &["ci", "--now"],
        &["ci", "--target"],
        &["commits", "HEAD", "HEAD~1"],
        &["prose", "--all"],
    ] {
        let _message = final_error(&policy(arguments).output()?, Exit::Usage)?;
    }
    Ok(())
}

#[test]
fn a_directory_without_a_policy_is_a_failure() -> TestResult {
    for operation in ["check", "ci"] {
        let output = policy(&[operation, "--root", "absent"]).output()?;
        let error = final_error(&output, Exit::Failure)?;
        let file = std::path::Path::new("absent").join(".config/rust-policy.toml");
        assert!(
            error.starts_with(&format!("{}: ", file.display())),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn the_feature_sets_of_a_package_are_arguments_for_cargo() -> TestResult {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let output = policy(&["features", "--root", root, "tmd750-emu", "thd75-repl"]).output()?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout)?,
        "-p tmd750-emu --features unicorn\n-p thd75-repl --features testing\n"
    );
    let output = policy(&["features", "--root", root, "absent"]).output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert_eq!(error, "no package absent in the workspace");
    Ok(())
}

/// This program stands in for Cargo here. It knows none of these commands, so
/// each of them fails.
#[test]
fn a_failure_does_not_hide_the_next_one() -> TestResult {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let output = policy(&["ci", "--root", root, "ax25-codec", "nmea-codec"])
        .env("CARGO", env!("CARGO_BIN_EXE_workspace-policy"))
        .output()?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let text = String::from_utf8(output.stderr)?;
    let (_, failed) = text
        .split_once("Error: failed commands: 4\n")
        .ok_or_else(|| format!("not all of them are named: {text}"))?;
    let failed: Vec<_> = failed
        .lines()
        .filter_map(|line| line.split_once(" failed with "))
        .map(|(command, _)| command)
        .collect();
    assert_eq!(
        failed,
        [
            "ax25-codec: cargo clippy --all-targets -- -D warnings",
            "ax25-codec: cargo test --no-fail-fast",
            "nmea-codec: cargo clippy --all-targets -- -D warnings",
            "nmea-codec: cargo test --no-fail-fast",
        ]
    );
    Ok(())
}

#[test]
fn help_that_nobody_reads_is_a_failure_and_no_panic() -> TestResult {
    let output = policy(&["--help"]).stdout(closed_pipe()?).output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}
