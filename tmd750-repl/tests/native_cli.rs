//! Native command-line behavior against a fake helper: argument validation,
//! paired-device inventory and selection, capture directories and reports, and
//! the exit status of each failure path.

use clap as _;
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

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn normalized_text(bytes: &[u8]) -> Result<String, std::str::Utf8Error> {
    Ok(std::str::from_utf8(bytes)?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

#[test]
fn native_help_does_not_open_the_helper_or_create_artifacts() -> TestResult {
    for command in [
        vec!["--help"],
        vec!["mcp", "probe", "--help"],
        vec!["mcp", "backup", "--help"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args([
                "--bluetooth-address",
                "01:23:45:67:89:AB",
                "--bluetooth-helper",
                "/not/a/native/helper",
            ])
            .args(&command)
            .output()?;
        assert!(result.status.success(), "{command:?}: {result:?}");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn automatic_bluetooth_local_commands_never_launch_discovery() -> TestResult {
    for command in [
        vec!["help"],
        vec!["terminal"],
        vec!["quit"],
        vec!["mcp", "menu", "list"],
        vec!["mcp", "settings", "list", "921"],
        vec!["mcp", "text", "list"],
        vec!["mcp", "backup", "--help"],
        vec!["dstar", "probe", "--help"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args(["--bluetooth", "--bluetooth-helper", "/not/a/native/helper"])
            .args(&command)
            .output()?;
        assert!(result.status.success(), "{command:?}: {result:?}");
        assert_eq!(
            std::fs::read_dir(directory.path())?.count(),
            0,
            "local commands cannot create captures"
        );
    }
    Ok(())
}

#[test]
fn closed_output_pipe_exits_unsuccessfully_without_panicking_or_discovery() -> TestResult {
    let directory = tempfile::tempdir()?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .stdout(closed_pipe()?)
        .args([
            "--bluetooth",
            "--bluetooth-helper",
            "/not/a/native/helper",
            "help",
        ])
        .output()?;
    let error = final_error(&result, Exit::Failure)?;
    assert!(
        error.starts_with("stdout output failed: "),
        "local help fails for this reason only: {error}"
    );
    assert_eq!(
        std::fs::read_dir(directory.path())?.count(),
        0,
        "no radio artifacts"
    );
    Ok(())
}

#[test]
fn a_wrong_command_line_ends_with_the_usage_code_before_any_radio_access() -> TestResult {
    for command in [
        vec!["--timestamp"],
        vec!["statsu"],
        vec!["mode", "c"],
        vec!["mcp", "backpu"],
        vec!["mcp", "probe", "--force"],
        vec!["dstar", "probe", "--force"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args(["--bluetooth", "--bluetooth-helper", "/not/a/native/helper"])
            .args(&command)
            .output()?;
        let error = final_error(&result, Exit::Usage)?;
        assert!(!error.contains("/not/a/native/helper"), "{error}");
        let files = std::fs::read_dir(directory.path())?.count();
        assert_eq!(files, 0, "{command:?} must create nothing");
    }
    Ok(())
}

#[test]
fn printed_lines_have_the_time_and_at_most_80_characters() -> TestResult {
    for command in [vec!["help"], vec!["mcp", "text", "list"]] {
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .arg("--timestamps")
            .args(&command)
            .output()?;
        assert!(result.status.success(), "{command:?}: {result:?}");
        let text = String::from_utf8(result.stdout)?;
        for line in text.lines() {
            assert!(line.chars().count() <= 80, "{line}");
            let time = line.get(..11).ok_or_else(|| line.to_owned())?;
            assert!(time.starts_with('[') && time.ends_with("] "), "{line}");
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_requested_log_is_announced_and_created_in_the_home_directory() -> TestResult {
    let home = tempfile::tempdir()?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .env("HOME", home.path())
        .env_remove("XDG_STATE_HOME")
        .args(["--log-level", "debug", "quit"])
        .output()?;
    assert!(result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let text = normalized_text(&result.stderr)?;
    let path = text.strip_prefix("Log file: ").ok_or("no announcement")?;
    let path = std::path::Path::new(path);
    assert!(path.starts_with(home.path()), "{text}");
    assert!(path.is_file(), "{text}");
    Ok(())
}

#[test]
fn native_writes_refuse_before_helper_validation_or_capture() -> TestResult {
    // macOS reads the backup first; every other host refuses native
    // Bluetooth before reading it.
    let expected = if cfg!(target_os = "macos") {
        "/not/a/backup"
    } else {
        "native Bluetooth is currently available only on macOS"
    };
    for command in [
        vec![
            "mcp",
            "menu",
            "apply",
            "--backup",
            "/not/a/backup",
            "--apply",
            "--profile",
            "PM Off",
            "radio.Beep",
            "true",
        ],
        vec![
            "mcp",
            "text",
            "set",
            "--backup",
            "/not/a/backup",
            "--expect",
            "OLD",
            "--apply",
            "pm-name-1",
            "NEW",
        ],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args([
                "--bluetooth-address",
                "01:23:45:67:89:AB",
                "--bluetooth-helper",
                "/not/a/native/helper",
            ])
            .args(&command)
            .output()?;
        assert!(!result.status.success(), "{command:?}: {result:?}");
        let stderr = String::from_utf8(result.stderr)?;
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("native Bluetooth supports"), "{stderr}");
        assert!(!stderr.contains("/not/a/native/helper"), "{stderr}");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn unsupported_native_operations_stop_before_helper_validation_or_capture() -> TestResult {
    for command in [
        vec!["mcp", "reentry-probe", "--approve-live-test"],
        vec!["mcp", "backup", "--position-memory"],
        vec!["mcp", "backup", "--startup-pictures"],
        vec![
            "mcp",
            "startup-picture",
            "apply",
            "--backup",
            "report.json",
            "--apply",
            "picture.bmp",
        ],
        vec!["dstar", "probe"],
        vec!["dstar", "probe", "--approve-live-test"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args([
                "--bluetooth-address",
                "01:23:45:67:89:AB",
                "--bluetooth-helper",
                "/not/a/native/helper",
            ])
            .args(&command)
            .output()?;
        assert!(!result.status.success(), "{command:?}: {result:?}");
        let stderr = String::from_utf8(result.stderr)?;
        assert!(stderr.contains("native Bluetooth"), "{stderr}");
        assert!(!stderr.contains("/not/a/native/helper"), "{stderr}");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn no_radio_helper(directory: &std::path::Path) -> TestResult<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let helper = directory.join("no radio helper");
    // Only record process launches and return the private SDP-deadline status.
    // This executable contains no Bluetooth or radio access implementation.
    std::fs::write(&helper, "#!/bin/sh\nprintf . >> opens\nexit 103\n")?;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
    Ok(helper)
}

#[cfg(target_os = "macos")]
fn inventory_only_helper(
    directory: &std::path::Path,
    records: &[(&str, &str)],
) -> TestResult<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let mut payload = b"KENWBT-READY-v2!".to_vec();
    for (address, name) in records {
        payload.extend_from_slice(&u16::try_from(address.len())?.to_be_bytes());
        payload.extend_from_slice(&u16::try_from(name.len())?.to_be_bytes());
        payload.extend_from_slice(address.as_bytes());
        payload.extend_from_slice(name.as_bytes());
    }
    payload.extend_from_slice(&[0; 4]);
    std::fs::write(directory.join("paired.bin"), payload)?;
    let helper = directory.join("inventory helper");
    // Emit only the local inventory fixture. Every attempted radio opening
    // records its exact selected address and fails before any radio access.
    std::fs::write(
        &helper,
        r#"#!/bin/sh
if [ "$KENWOOD_BT_HELPER_CONTROL_MODE" = paired ]; then
    printf . >> inventories
    /bin/cat paired.bin
    exit 0
fi
printf '%s\n' "$KENWOOD_BT_HELPER_DEVICE" >> selected
exit 103
"#,
    )?;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
    Ok(helper)
}

#[cfg(target_os = "macos")]
#[test]
fn automatic_bluetooth_uses_one_inventory_and_the_selected_helper_for_opening() -> TestResult {
    for command in [vec![], vec!["status"], vec!["mcp", "backup"]] {
        let directory = tempfile::tempdir()?;
        let helper = inventory_only_helper(
            directory.path(),
            &[("01:23:45:67:89:AB", "stm32mp1-ex5240")],
        )?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .stdin(std::process::Stdio::piped())
            .args(["--bluetooth", "--bluetooth-helper"])
            .arg(&helper)
            .args(&command)
            .output()?;
        assert!(
            !result.status.success(),
            "fake opening must fail: {command:?}"
        );
        assert_eq!(
            std::fs::read(directory.path().join("inventories"))?,
            b".",
            "one inventory selects the session endpoint"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("selected"))?,
            "01-23-45-67-89-AB\n01-23-45-67-89-AB\n",
            "both bounded attempts must use the selected address and fake helper"
        );
        let captures =
            std::fs::read_dir(directory.path().join("captures"))?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            captures.len(),
            1,
            "one requested operation creates one capture"
        );
        let capture = captures.first().ok_or("capture missing")?.path();
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(capture.join("report.json"))?)?;
        assert_eq!(
            report.get("requested_address"),
            Some(&serde_json::json!("01-23-45-67-89-AB")),
            "automatic selection remains exact-address evidence"
        );
        assert_eq!(
            report.get("helper_executable"),
            Some(&serde_json::to_value(helper)?),
            "inventory and opening share the chosen helper"
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn ambiguous_paired_radios_are_listed_without_attempting_any_open() -> TestResult {
    let directory = tempfile::tempdir()?;
    let helper = inventory_only_helper(
        directory.path(),
        &[
            ("01:23:45:67:89:AB", "TM-D750"),
            ("01:23:45:67:89:AC", "TM-D750"),
        ],
    )?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args(["--bluetooth", "--bluetooth-helper"])
        .arg(helper)
        .arg("status")
        .output()?;
    assert!(
        !result.status.success(),
        "ambiguous inventory must be refused"
    );
    let error = normalized_text(&result.stderr)?;
    for detail in [
        "ambiguous",
        "01-23-45-67-89-AB",
        "01-23-45-67-89-AC",
        "--bluetooth-address",
    ] {
        assert!(
            error.contains(detail),
            "actionable selection detail missing: {error}"
        );
    }
    assert!(
        !directory.path().join("selected").exists(),
        "no candidate may be opened"
    );
    assert!(
        !directory.path().join("captures").exists(),
        "selection failure has no radio capture"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_native_with_failed_helper(command: &[&str]) -> TestResult<serde_json::Value> {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir()?;
    let helper = no_radio_helper(directory.path())?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        // A real pipe with EOF exercises prompt setup without a terminal or
        // inherited stdin. Startup mode commands must not read it at all.
        .stdin(std::process::Stdio::piped())
        .args([
            "--bluetooth-address",
            "01:23:45:67:89:AB",
            "--bluetooth-helper",
        ])
        .arg(&helper)
        .args(command)
        .output()?;
    assert!(!result.status.success(), "{command:?}: {result:?}");
    assert_eq!(
        std::fs::read(directory.path().join("opens"))?,
        b"..",
        "native CLI admission must reach exactly two bounded fake-helper attempts"
    );
    let captures =
        std::fs::read_dir(directory.path().join("captures"))?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        captures.len(),
        1,
        "one CLI operation must create one capture"
    );
    let capture = captures.first().ok_or("capture missing")?.path();
    for (path, mode) in [
        (directory.path().join("captures"), 0o700),
        (capture.clone(), 0o700),
        (capture.join("transcript.jsonl"), 0o600),
        (capture.join("report.json"), 0o600),
    ] {
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            mode,
            "{} must be private",
            path.display()
        );
    }
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(capture.join("report.json"))?)?;
    assert_eq!(
        report.get("transport"),
        Some(&serde_json::json!("native_bluetooth")),
        "native commands must retain their selected transport provenance"
    );
    assert_eq!(
        report.get("requested_address"),
        Some(&serde_json::json!("01-23-45-67-89-AB")),
        "native commands must retain the exact normalized address selection"
    );
    let events: Vec<serde_json::Value> = std::fs::read_to_string(capture.join("transcript.jsonl"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let kinds: Vec<_> = events
        .iter()
        .map(|event| {
            event
                .pointer("/event/kind")
                .and_then(serde_json::Value::as_str)
        })
        .collect();
    assert_eq!(
        kinds,
        [
            Some("native_open_requested"),
            Some("native_open_failed"),
            Some("native_open_retry_wait"),
            Some("native_open_retry_wait_completed"),
            Some("native_open_requested"),
            Some("native_open_failed"),
        ],
        "CLI admission must not send CAT or enter another transport workflow"
    );
    Ok(report)
}

#[cfg(target_os = "macos")]
#[test]
fn native_prompt_and_mode_startup_commands_reach_captured_sessions() -> TestResult {
    for (command, mode) in [
        (vec![], "batch"),
        (vec!["mode", "b"], "startup"),
        (vec!["MODE b"], "startup"),
        (vec!["DV", "a"], "startup"),
        (vec!["FM", "b"], "startup"),
    ] {
        let report = run_native_with_failed_helper(&command)?;
        assert_eq!(
            report.get("operation"),
            Some(&serde_json::json!("cat_session")),
            "{command:?}"
        );
        assert_eq!(report.get("format_version"), Some(&serde_json::json!(1)));
        assert_eq!(report.get("mode"), Some(&serde_json::json!(mode)));
        assert_eq!(
            report.pointer("/outcome/session"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(
            report.pointer("/outcome/endpoint"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(
            report.get("input_close_error"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(report.get("signal_error"), Some(&serde_json::Value::Null));
        assert_eq!(
            report
                .pointer("/outcome/opening/attempts")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(2)
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn native_backup_startup_reaches_its_distinct_configuration_report() -> TestResult {
    let report = run_native_with_failed_helper(&["mcp", "backup"])?;
    assert_eq!(
        report.get("operation"),
        Some(&serde_json::json!({"kind":"configuration_backup"}))
    );
    assert_eq!(report.get("format_version"), Some(&serde_json::json!(4)));
    assert_eq!(
        report.get("first_reply_timeout_milliseconds"),
        Some(&serde_json::json!(10_000))
    );
    assert_eq!(
        report.get("post_exit_reply_bound_milliseconds"),
        Some(&serde_json::json!(30_000))
    );
    for field in [
        "original",
        "original_endpoint",
        "fresh_cat",
        "fresh_opening",
        "fresh_endpoint",
    ] {
        assert_eq!(
            report.pointer(&format!("/workflow/{field}")),
            Some(&serde_json::Value::Null)
        );
    }
    assert_eq!(
        report
            .pointer("/workflow/original_opening/attempts")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    Ok(())
}

#[test]
fn automatic_start_validates_arguments_before_any_endpoint_or_capture() -> TestResult {
    for command in [
        vec!["dstar", "start"],
        vec!["dstar", "start", "INVALIDCALLSIGN"],
        vec!["dstar", "start", "KQ4NIT", "REF030!"],
        vec!["dstar", "start", "KQ4NIT", "REF030C", "extra"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args([
                "--bluetooth-address",
                "01:23:45:67:89:AB",
                "--bluetooth-helper",
                "/not/a/native/helper",
            ])
            .args(command)
            .output()?;
        assert!(!result.status.success(), "{result:?}");
        assert!(!String::from_utf8(result.stderr)?.contains("/not/a/native/helper"));
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn startup_refusal_precedes_bluetooth_helper_validation_and_capture() -> TestResult {
    let directory = tempfile::tempdir()?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args([
            "--bluetooth-address",
            "01:23:45:67:89:AB",
            "--bluetooth-helper",
            "/not/a/native/helper",
            "dstar",
            "start",
            "KQ4NIT",
            "REF030C",
        ])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    let stderr = String::from_utf8(result.stderr)?;
    assert!(
        !stderr.contains("supports only"),
        "D-STAR must be admitted by the CLI: {stderr}"
    );
    assert!(
        !stderr.contains("/not/a/native/helper"),
        "USB selection must precede helper validation: {stderr}"
    );
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn unsupported_start_refuses_aliases_case_and_quoted_commands_before_io() -> TestResult {
    for explicit_bluetooth in [false, true] {
        for command in [
            vec!["dstar", "start", "KQ4NIT", "REF030C"],
            vec!["d-star", "start", "KQ4NIT", "REF030C"],
            vec!["D-STAR", "START", "KQ4NIT", "REF030C"],
            vec!["dstar start KQ4NIT REF030C"],
            vec!["D-STAR START KQ4NIT REF030C"],
            vec!["dstar start", "KQ4NIT", "REF030C"],
        ] {
            let directory = tempfile::tempdir()?;
            let mut process = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"));
            let _configured = process.current_dir(directory.path());
            if explicit_bluetooth {
                let _configured = process.args([
                    "--bluetooth-address",
                    "01:23:45:67:89:AB",
                    "--bluetooth-helper",
                    "/not/a/native/helper",
                ]);
            }
            let result = process.args(&command).output()?;
            assert!(!result.status.success(), "{command:?}: {result:?}");
            let stderr = normalized_text(&result.stderr)?;
            assert!(
                stderr.contains("no supported D-STAR configuration layout for KenwoodTerminal"),
                "parsed startup must refuse an unverified configuration before endpoint discovery: {command:?}: {stderr}"
            );
            assert!(!stderr.contains("/not/a/native/helper"), "{stderr}");
            assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
        }
    }
    Ok(())
}

#[test]
fn removed_startup_control_option_is_rejected_before_io() -> TestResult {
    let directory = tempfile::tempdir()?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args([
            "--control-port",
            "/not/a/control/port",
            "--port",
            "/not/a/manual/port",
            "dstar start KQ4NIT REF030C",
        ])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    let stderr = normalized_text(&result.stderr)?;
    assert!(stderr.contains("unknown or malformed command"), "{stderr}");
    assert!(stderr.contains("--control-port"), "{stderr}");
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    Ok(())
}

#[test]
fn automatic_start_rejects_custom_baud_before_endpoint_discovery() -> TestResult {
    for command in [
        vec!["dstar", "start", "KQ4NIT", "REF030C"],
        vec!["D-STAR START KQ4NIT REF030C"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args(["--baud", "19200"])
            .args(&command)
            .output()?;
        assert!(!result.status.success(), "{command:?}: {result:?}");
        let stderr = normalized_text(&result.stderr)?;
        assert!(stderr.contains("--baud needs --port"), "{stderr}");
        assert!(!stderr.contains("/not/a/usb/radio"), "{stderr}");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn explicit_port_refuses_unverified_configuration_before_opening() -> TestResult {
    for command in [
        vec!["dstar", "start", "KQ4NIT", "REF030C"],
        vec!["D-STAR START KQ4NIT REF030C"],
    ] {
        let directory = tempfile::tempdir()?;
        let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args(["--port", "/not/a/manual/port", "--baud", "19200"])
            .args(&command)
            .output()?;
        assert!(!result.status.success(), "{command:?}: {result:?}");
        let stderr = normalized_text(&result.stderr)?;
        assert!(
            stderr.contains("no supported D-STAR configuration layout for KenwoodTerminal"),
            "{stderr}"
        );
        assert!(!stderr.contains("/not/a/manual/port"), "{stderr}");
        assert!(!stderr.contains("--baud needs --port"), "{stderr}");
        assert!(
            !stderr.contains("USB endpoint") && !stderr.contains("paired"),
            "{stderr}"
        );
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn failed_sdp_deadline_is_visible_and_captured_without_radio_traffic() -> TestResult {
    use kenwood_transport::TransportError;
    use kenwood_transport::error::BluetoothOpenStage;

    let directory = tempfile::tempdir()?;
    let helper = no_radio_helper(directory.path())?;
    let result = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args([
            "--bluetooth-address",
            "01:23:45:67:89:AB",
            "--bluetooth-helper",
        ])
        .arg(&helper)
        .args(["mcp", "probe", "--output", "observation"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(std::fs::read(directory.path().join("opens"))?, b"..");
    let expected = TransportError::BluetoothOpen {
        stage: BluetoothOpenStage::SdpDeadline,
    }
    .to_string();
    let readable = normalized_text(&result.stderr)?;
    assert!(readable.contains(&expected), "{readable}");
    let capture = directory.path().join("observation");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(capture.join("report.json"))?)?;
    assert_eq!(report.get("format_version"), Some(&serde_json::json!(3)));
    assert_eq!(
        report.get("first_reply_timeout_milliseconds"),
        Some(&serde_json::json!(10_000))
    );
    assert_eq!(
        report.get("post_exit_reply_bound_milliseconds"),
        Some(&serde_json::json!(30_000))
    );
    assert_eq!(
        report.get("maximum_original_open_attempts"),
        Some(&serde_json::json!(2))
    );
    assert_eq!(
        report.get("open_retry_delay_milliseconds"),
        Some(&serde_json::json!(1000))
    );
    let workflow = report.get("workflow").ok_or("native workflow absent")?;
    assert_eq!(
        workflow
            .pointer("/original_opening/attempts/0/error/error/message")
            .and_then(serde_json::Value::as_str),
        Some(expected.as_str())
    );
    assert_eq!(
        workflow
            .pointer("/original_opening/attempts/1/error/error/message")
            .and_then(serde_json::Value::as_str),
        Some(expected.as_str())
    );
    assert_eq!(
        workflow
            .pointer("/original_opening/attempts")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    for field in [
        "original_endpoint",
        "original",
        "fresh_endpoint",
        "fresh_opening",
        "fresh_cat",
    ] {
        assert_eq!(workflow.get(field), Some(&serde_json::Value::Null));
    }
    let events: Vec<serde_json::Value> = std::fs::read_to_string(capture.join("transcript.jsonl"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let kinds: Vec<_> = events
        .iter()
        .map(|event| {
            event
                .pointer("/event/kind")
                .and_then(serde_json::Value::as_str)
        })
        .collect();
    assert_eq!(
        kinds,
        [
            Some("native_open_requested"),
            Some("native_open_failed"),
            Some("native_open_retry_wait"),
            Some("native_open_retry_wait_completed"),
            Some("native_open_requested"),
            Some("native_open_failed"),
        ]
    );
    assert_eq!(
        std::fs::read(capture.join("post-exit-transcript.jsonl"))?,
        [0_u8; 0]
    );
    Ok(())
}

/// A helper with a simulated radio behind it, which answers the commands in
/// `radio.tsv` and nothing else.
///
/// It begins as the real helper does, with its greeting, the address it was
/// asked for and the number of the channel it opened. Like the real one it
/// ignores Ctrl-C and exits when its input ends.
#[cfg(target_os = "macos")]
fn radio_helper(directory: &std::path::Path) -> TestResult<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::write(
        directory.join("radio.tsv"),
        include_str!("fixtures/radio.tsv"),
    )?;
    let helper = directory.join("radio helper");
    std::fs::write(
        &helper,
        r#"#!/bin/bash
trap '' INT
printf 'KENWBT-READY-v2!%s\033' "$KENWOOD_BT_HELPER_DEVICE"
while IFS= read -r -d $'\r' command; do
    while IFS=$'\t' read -r known reply; do
        if [ "$command" = "$known" ]; then printf '%s\r' "$reply"; fi
    done < radio.tsv
done
"#,
    )?;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
    Ok(helper)
}

#[cfg(target_os = "macos")]
#[test]
fn status_prints_what_the_radio_is_doing_as_a_command_and_in_a_session() -> TestResult {
    use std::io::Write;
    use std::process::Stdio;

    let expected = "\
Radio: TM-D750; firmware: 1.02; type: K,2,1.
Band A (PTT)
  145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz
  VFO, squelch closed, signal S0
  power High, squelch level 7, volume 40, attenuator off
Band B (control)
  446.000000 MHz DV, simplex, step 12.5 kHz, UR CQCQCQ
  Memory 021, squelch open, signal S9
  power Low, squelch level 31, volume 0, attenuator on
Display: dual band
TNC: APRS on band A
Beacon: Auto
VOX: off
DV Gateway: Off
GPS: on, PC output off
Bluetooth: on
";
    for (command, input) in [(["status"].as_slice(), ""), (&[], "status\n")] {
        let directory = tempfile::tempdir()?;
        let helper = radio_helper(directory.path())?;
        let mut program = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
            .current_dir(directory.path())
            .args(["--bluetooth-address", "01:23:45:67:89:AB"])
            .arg("--bluetooth-helper")
            .arg(&helper)
            .args(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = program.stdin.take().ok_or("no input")?;
        stdin.write_all(input.as_bytes())?;
        drop(stdin);
        let result = program.wait_with_output()?;
        assert!(result.status.success(), "{command:?}: {result:?}");
        let printed = String::from_utf8(result.stdout)?;
        assert!(printed.contains(expected), "{command:?}: {printed}");
    }
    Ok(())
}

/// Run the program on the simulated radio, press Ctrl-C once it watches, and
/// return its exit status with every line it printed after that.
#[cfg(target_os = "macos")]
fn watch_until_ctrl_c(
    command: &[&str],
    input: &str,
) -> TestResult<(std::process::ExitStatus, Vec<String>)> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;

    let directory = tempfile::tempdir()?;
    let helper = radio_helper(directory.path())?;
    let mut program = Command::new(env!("CARGO_BIN_EXE_tmd750-repl"))
        .current_dir(directory.path())
        .args([
            "--bluetooth-address",
            "01:23:45:67:89:AB",
            "--bluetooth-helper",
        ])
        .arg(&helper)
        .args(command)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let group = Pid::from_raw(i32::try_from(program.id())?);
    let (finished, unfinished) = mpsc::channel::<()>();
    let limit = std::thread::spawn(move || {
        if unfinished.recv_timeout(Duration::from_secs(30)) == Err(mpsc::RecvTimeoutError::Timeout)
        {
            let _already_gone = killpg(group, Signal::SIGKILL);
        }
    });

    let mut stdin = program.stdin.take().ok_or("no input")?;
    stdin.write_all(input.as_bytes())?;
    drop(stdin);
    let mut lines = BufReader::new(program.stdout.take().ok_or("no output")?).lines();
    let watching = lines
        .by_ref()
        .map_while(Result::ok)
        .any(|line| line.starts_with("Printing changes until Ctrl-C"));
    // A terminal sends Ctrl-C to the helper as well.
    killpg(group, Signal::SIGINT)?;
    let rest = lines.collect::<Result<Vec<_>, _>>()?;
    let status = program.wait()?;
    drop(finished);
    limit.join().map_err(|_panic| "the time limit failed")?;
    assert!(watching, "{command:?} never watched: {status}, {rest:?}");
    Ok((status, rest))
}

#[cfg(target_os = "macos")]
#[test]
fn ctrl_c_ends_a_watch_and_the_bluetooth_session_goes_on() -> TestResult {
    for (command, input, after) in [
        ([].as_slice(), "watch\nmode\n", "Band A mode: FM."),
        (&["watch"], "", "Native CAT report:"),
    ] {
        let (status, lines) = watch_until_ctrl_c(command, input)?;
        let printed = |text: &str| lines.iter().position(|line| line == text);
        let ended = printed("Interrupted; no longer watching.");
        assert!(ended.is_some() && ended < printed(after), "{lines:?}");
        assert!(
            status.success(),
            "Ctrl-C is how a watch ends, not a failure: {lines:?}"
        );
    }
    Ok(())
}
