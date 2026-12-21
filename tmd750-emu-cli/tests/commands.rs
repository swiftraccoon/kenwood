//! Recordings, and the plans for QEMU.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use clap as _;
use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};
#[cfg(feature = "unicorn")]
use durable_file as _;
use kenwood_transport as _;
use tmd750_emu as _;
use tmd750_fw as _;
use tokio as _;

mod common;
use common::{cli, finish};

type TestResult = Result<(), Box<dyn Error>>;

fn write_pair(dir: &Path, baseline: &str, candidate: &str) -> std::io::Result<(PathBuf, PathBuf)> {
    let baseline_path = dir.join("baseline.jsonl");
    let candidate_path = dir.join("candidate.jsonl");
    fs::write(&baseline_path, baseline)?;
    fs::write(&candidate_path, candidate)?;
    Ok((baseline_path, candidate_path))
}

#[test]
fn compare_matches_recorded_candidate() -> TestResult {
    let dir = tempfile::tempdir()?;
    let line = "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\n";
    let (baseline, candidate) = write_pair(dir.path(), line, line)?;
    let output = cli()
        .arg("compare")
        .arg(&baseline)
        .arg("--candidate")
        .arg(&candidate)
        .output()?;
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(0), "compare success exit code: {stderr}");
    assert!(
        stdout.contains("1 exchanges matched"),
        "success output: {stdout}"
    );
    Ok(())
}

#[test]
fn a_closed_pipe_is_a_failure_and_no_panic() -> TestResult {
    let dir = tempfile::tempdir()?;
    let line = "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\n";
    let (baseline, candidate) = write_pair(dir.path(), line, line)?;
    let mut compare = cli();
    let _command = compare
        .arg("compare")
        .arg(&baseline)
        .arg("--candidate")
        .arg(&candidate);
    let mut help = cli();
    let _command = help.arg("--help");
    for mut command in [compare, help] {
        let output = command.stdout(closed_pipe()?).output()?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(
            error.starts_with("stdout output failed: "),
            "{command:?}: {error}"
        );
    }
    Ok(())
}

#[test]
fn compare_reports_mismatch() -> TestResult {
    let dir = tempfile::tempdir()?;
    let baseline = "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\n";
    let candidate = "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0305\"}\n";
    let (baseline_path, candidate_path) = write_pair(dir.path(), baseline, candidate)?;
    let output = cli()
        .arg("compare")
        .arg(&baseline_path)
        .arg("--candidate")
        .arg(&candidate_path)
        .output()?;
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(3), "mismatch exit code: {stderr}");
    assert!(
        stdout.contains("first difference at exchange 0, reply byte 1"),
        "mismatch detail: {stdout}"
    );
    Ok(())
}

#[test]
fn compare_rejects_trailing_exchange() -> TestResult {
    let dir = tempfile::tempdir()?;
    let baseline = "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\n";
    let candidate = concat!(
        "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\n",
        "{\"label\":null,\"request_hex\":\"0506\",\"response_hex\":\"0708\"}\n"
    );
    let (baseline_path, candidate_path) = write_pair(dir.path(), baseline, candidate)?;
    let output = cli()
        .arg("compare")
        .arg(&baseline_path)
        .arg("--candidate")
        .arg(&candidate_path)
        .output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(1), "trailing exchange exit code: {stderr}");
    assert!(
        stderr.contains("unconsumed exchange"),
        "trailing exchange message: {stderr}"
    );
    Ok(())
}

#[test]
fn compare_rejects_empty_baseline() -> TestResult {
    let dir = tempfile::tempdir()?;
    let baseline = dir.path().join("empty.jsonl");
    fs::write(&baseline, "")?;
    let output = cli().arg("compare").arg(&baseline).output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(1), "empty baseline exit code: {stderr}");
    assert!(
        stderr.contains("baseline contains no exchanges"),
        "empty baseline message: {stderr}"
    );
    Ok(())
}

#[test]
fn compare_reports_path_and_line_on_parse_failure() -> TestResult {
    let dir = tempfile::tempdir()?;
    let baseline = dir.path().join("broken.jsonl");
    fs::write(
        &baseline,
        "{\"label\":null,\"request_hex\":\"0102\",\"response_hex\":\"0304\"}\nnot-json\n",
    )?;
    let output = cli().arg("compare").arg(&baseline).output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(1), "parse failure exit code: {stderr}");
    let location = format!("{}:2", baseline.display());
    assert!(
        stderr.contains(&location),
        "parse failure location {location}: {stderr}"
    );
    Ok(())
}

#[test]
fn syntax_error_exits_with_clap_code() -> TestResult {
    let output = cli().arg("compare").output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(2), "syntax error exit code: {stderr}");
    assert!(stderr.contains("Usage"), "syntax error usage: {stderr}");
    Ok(())
}

#[cfg(not(feature = "unicorn"))]
#[cfg(not(feature = "unicorn"))]
#[test]
fn a_build_without_the_emulator_has_no_firmware() -> TestResult {
    for argument in ["radio", "mcu-run", "variables", "--env"] {
        let (code, _stdout, stderr) = finish(cli().arg(argument).output()?)?;
        assert_eq!(code, Some(2), "{argument} is not known: {stderr}");
        assert!(stderr.contains(argument), "it is named: {stderr}");
    }
    let (_code, help, _stderr) = finish(cli().arg("--help").output()?)?;
    assert!(
        help.contains("They need the cargo feature unicorn."),
        "the help says what the build does not have: {help}"
    );
    Ok(())
}

#[test]
fn head_plan_is_pure_and_resolves_relative_workdir() -> TestResult {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    let workdir = dir.path().canonicalize()?.join("work");
    #[cfg(not(unix))]
    let workdir = dir.path().join("work");
    let output = cli()
        .current_dir(dir.path())
        .args(["head-plan", "--workdir", "work", "--runner", "qemu-arm"])
        .output()?;
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(0), "pure plan exit code: {stderr}");
    assert!(!workdir.exists(), "pure planning created workdir");
    assert!(
        stdout.contains("prepared: false"),
        "prepared flag: {stdout}"
    );
    let root = workdir.join("root");
    let root_text = root.display().to_string();
    assert!(
        stdout.contains(&format!("working directory: {root_text}")),
        "working directory: {stdout}"
    );
    assert!(
        stdout.contains(&format!("fake root: {root_text}")),
        "absolute root: {stdout}"
    );
    let program = workdir.join("rootfs").join("usr/bin/ex5240-Head_main");
    let program_text = program.display().to_string();
    assert!(
        stdout.contains(&format!("program: {program_text}")),
        "absolute program: {stdout}"
    );
    assert!(stdout.contains("env PATH="), "PATH displayed: {stdout}");
    assert!(
        stdout.contains("env TMD750_EMU_LOG="),
        "log env displayed: {stdout}"
    );
    assert!(
        stdout.contains("env LD_LIBRARY_PATH=/etc/dstar/wx/lib"),
        "library env displayed: {stdout}"
    );
    let second = cli()
        .current_dir(dir.path())
        .args(["head-plan", "--workdir", "work", "--runner", "qemu-arm"])
        .output()?;
    let (second_code, _stdout, second_stderr) = finish(second)?;
    assert_eq!(
        second_code,
        Some(0),
        "repeated pure plan exit code: {second_stderr}"
    );
    Ok(())
}

#[test]
fn head_plan_uses_guest_program_for_bwrap() -> TestResult {
    let dir = tempfile::tempdir()?;
    let output = cli()
        .current_dir(dir.path())
        .args(["head-plan", "--workdir", "work", "--runner", "bwrap"])
        .output()?;
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(0), "bwrap plan exit code: {stderr}");
    assert!(
        stdout.contains("program: /usr/bin/ex5240-Head_main"),
        "guest program: {stdout}"
    );
    assert!(
        stdout.contains("working directory: none"),
        "bwrap working directory: {stdout}"
    );
    assert!(
        !dir.path().join("work").exists(),
        "bwrap pure plan created workdir"
    );
    Ok(())
}

#[test]
fn head_plan_prepare_creates_root_and_preserves_fresh_root_rule() -> TestResult {
    let dir = tempfile::tempdir()?;
    let workdir = dir.path().join("work");
    let output = cli()
        .current_dir(dir.path())
        .args([
            "head-plan",
            "--workdir",
            "work",
            "--runner",
            "qemu-arm",
            "--prepare",
        ])
        .output()?;
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(0), "prepare exit code: {stderr}");
    assert!(stdout.contains("prepared: true"), "prepared flag: {stdout}");
    let root = workdir.join("root");
    assert!(root.join("dev/ttySTM0").is_file(), "an empty device");
    for script in ["usr/local/bin/sudo", "usr/bin/ircddbgatewayd"] {
        assert!(root.join(script).is_file(), "the script {script}");
    }
    let second = cli()
        .current_dir(dir.path())
        .args([
            "head-plan",
            "--workdir",
            "work",
            "--runner",
            "qemu-arm",
            "--prepare",
        ])
        .output()?;
    let (second_code, _stdout, second_stderr) = finish(second)?;
    assert_eq!(
        second_code,
        Some(1),
        "fresh root exit code: {second_stderr}"
    );
    assert!(
        second_stderr.contains("root"),
        "fresh root message: {second_stderr}"
    );
    Ok(())
}

#[test]
fn head_plan_run_requires_bwrap_before_preparation() -> TestResult {
    let dir = tempfile::tempdir()?;
    let workdir = dir.path().join("work");
    let output = cli()
        .current_dir(dir.path())
        .args([
            "head-plan",
            "--workdir",
            "work",
            "--runner",
            "qemu-arm",
            "--run",
        ])
        .output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(1), "unsupported runner exit code: {stderr}");
    assert!(stderr.contains("bwrap"), "bwrap requirement: {stderr}");
    assert!(!workdir.exists(), "unsupported run created workdir");
    Ok(())
}

#[test]
fn full_system_preview_is_independent_of_input_availability() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut command = cli();
    let _command = command.current_dir(dir.path()).args([
        "full-system-plan",
        "--kernel",
        "kernel.img",
        "--rootfs",
        "rootfs.img",
        "--dtb",
        "board.dtb",
    ]);
    let (code, stdout, stderr) = finish(command.output()?)?;
    assert_eq!(code, Some(0), "preview failed: {stderr}");
    assert!(stdout.contains("board.dtb"), "preview includes device tree");
    let (code, _, stderr) = finish(command.arg("--run").output()?)?;
    assert_eq!(code, Some(1), "missing inputs should fail execution");
    assert!(
        stderr.contains("kernel.img"),
        "report missing kernel: {stderr}"
    );
    assert!(
        dir.path().read_dir()?.next().is_none(),
        "no workspace files created"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn full_system_run_failure_includes_stdout() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let kernel = dir.path().join("kernel.img");
    let rootfs = dir.path().join("rootfs.img");
    fs::write(&kernel, b"kernel")?;
    fs::write(&rootfs, b"rootfs")?;
    let bin = dir.path().join("bin");
    fs::create_dir(&bin)?;
    let qemu = bin.join("qemu-system-arm");
    fs::write(
        &qemu,
        b"#!/bin/sh\nprintf 'child stdout\\n'\nprintf 'child stderr\\n' >&2\nexit 3\n",
    )?;
    let mut permissions = fs::metadata(&qemu)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&qemu, permissions)?;
    let output = cli()
        .env("PATH", &bin)
        .arg("full-system-plan")
        .arg("--kernel")
        .arg(&kernel)
        .arg("--rootfs")
        .arg(&rootfs)
        .arg("--run")
        .output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(1), "failed run exit code: {stderr}");
    assert!(stderr.contains("child stdout"), "stdout included: {stderr}");
    assert!(stderr.contains("child stderr"), "stderr included: {stderr}");
    assert!(
        stderr.contains("exit_code=Some(3)"),
        "exit code included: {stderr}"
    );
    Ok(())
}
