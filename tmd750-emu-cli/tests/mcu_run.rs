//! The `mcu-run` subcommand with a few made-up instructions in place of the
//! firmware.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use clap as _;
use cli_console as _;
use durable_file as _;
use kenwood_transport as _;
use tmd750_emu as _;
use tmd750_fw::release::FirmwareVersion;
use tmd750_fw::testing::Release;
use tokio as _;

mod common;
use common::{cli, finish};

type TestResult = Result<(), Box<dyn Error>>;

const MMIO_BASE_MOVE: u32 = 0xE3A0_1101;
const MMIO_STORE: u32 = 0xE581_0000;
const UNMAPPED_BASE_MOVE: u32 = 0xE3A0_1203;
const UNMAPPED_LOAD: u32 = 0xE591_2000;
const PAGE_STEP: u32 = 0xE281_1A01;
const BRANCH_SELF: u32 = 0xEAFF_FFFE;

/// Address of the code in a [`deck_image`] with `--probe`.
const PROBE_ENTRY: u32 = 0x0010_0000;
/// Address of the code in a [`deck_image`] without it.
const RAM_ENTRY: u32 = 0xC010_0000;

/// A deck image with `code` 0x100000 bytes after the start of the payload. The
/// reset vector loads `entry`.
fn deck_image(entry: u32, code: &[u32]) -> Vec<u8> {
    let mut section = vec![0; 0x0010_0000];
    section.extend(code.iter().flat_map(|word| word.to_le_bytes()));
    let release = Release {
        sections: [section, Vec::new(), Vec::new()],
        entry,
        ..Release::new(FirmwareVersion::V102)
    };
    release.deck_image()
}

/// Write a deck image that starts at its code with `--probe`.
fn write_deck(dir: &Path, name: &str, code: &[u32]) -> std::io::Result<PathBuf> {
    let path = dir.join(name);
    fs::write(&path, deck_image(PROBE_ENTRY, code))?;
    Ok(path)
}

fn run_mcu_run(image: &Path, args: &[&str]) -> std::io::Result<Output> {
    cli()
        .args(["mcu-run", "--firmware"])
        .arg(image)
        .args(args)
        .output()
}

/// Number of accesses and writes in the output.
fn listed(stdout: &str) -> usize {
    stdout.lines().filter(|line| line.starts_with("  ")).count()
}

#[test]
fn mcu_run_rejects_zero_instructions() -> TestResult {
    let output = cli().args(["mcu-run", "--instructions", "0"]).output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(2), "invalid budget exit code: {stderr}");
    assert!(
        stderr.contains("nonzero"),
        "invalid budget message: {stderr}"
    );
    Ok(())
}

#[test]
fn mcu_run_rejects_tagged_entry_and_unmapped_stack() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = write_deck(dir.path(), "registers.bin", &[BRANCH_SELF])?;
    for args in [
        ["--thumb", "--entry", "0x00100001"],
        ["--probe", "--sp", "0x30000000"],
        ["--probe", "--sp", "3"],
    ] {
        let output = run_mcu_run(&path, &args)?;
        assert_eq!(output.status.code(), Some(1), "invalid register {args:?}");
        assert!(!output.stderr.is_empty(), "invalid register diagnostic");
    }
    Ok(())
}

#[test]
fn mcu_run_thumb_requires_an_explicit_entry() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = write_deck(dir.path(), "thumb.bin", &[BRANCH_SELF])?;
    let (exit, _stdout, stderr) = finish(run_mcu_run(&path, &["--probe", "--thumb"])?)?;
    assert_eq!(exit, Some(2), "missing entry exit code: {stderr}");
    assert!(
        stderr.contains("--entry"),
        "missing entry message: {stderr}"
    );
    Ok(())
}

#[test]
fn mcu_run_starts_thumb_code_at_its_entry() -> TestResult {
    let dir = tempfile::tempdir()?;
    // movs r0, #5; b .
    let path = write_deck(dir.path(), "thumb.bin", &[0xE7FE_2005])?;
    let args = ["--entry", "0xc0100000", "--thumb", "--instructions", "1"];
    let (exit, stdout, stderr) = finish(run_mcu_run(&path, &args)?)?;
    assert_eq!(exit, Some(0), "exit code: {stderr}");
    for line in ["pc: 0xc0100002\n", "r0: 0x00000005\n"] {
        assert!(stdout.contains(line), "{line}: {stdout}");
    }
    Ok(())
}

#[test]
fn mcu_run_needs_an_entry_when_the_reset_vector_points_outside_the_map() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("linked-high.bin");
    fs::write(&path, deck_image(RAM_ENTRY, &[BRANCH_SELF]))?;
    let args = ["--probe", "--policy", "strict", "--instructions", "1"];
    let (exit, stdout, stderr) = finish(run_mcu_run(&path, &args)?)?;
    assert_eq!(exit, Some(1), "outside reset address: {stderr}");
    assert!(stdout.is_empty(), "nothing ran: {stdout}");
    assert!(
        stderr.contains("reset address 0xc0100000") && stderr.contains("explicit entry"),
        "the message names the address and the remedy: {stderr}"
    );
    let entry = ["--entry", "0x00100000"];
    let (exit, stdout, stderr) = finish(run_mcu_run(&path, &[&args[..], &entry[..]].concat())?)?;
    assert_eq!(exit, Some(0), "explicit entry: {stderr}");
    assert!(stdout.contains("pc: 0x00100000"), "entry used: {stdout}");
    Ok(())
}

#[test]
fn mcu_run_reports_event_log_below_and_at_cap() -> TestResult {
    let dir = tempfile::tempdir()?;
    for count in [1023_usize, 1024] {
        let mut code = vec![MMIO_BASE_MOVE];
        code.extend(std::iter::repeat_n(MMIO_STORE, count));
        code.push(BRANCH_SELF);
        let path = write_deck(dir.path(), &format!("events-{count}.bin"), &code)?;
        let instructions = (1 + count).to_string();
        let output = run_mcu_run(
            &path,
            &[
                "--probe",
                "--policy",
                "modeled",
                "--instructions",
                instructions.as_str(),
            ],
        )?;
        let (exit, stdout, stderr) = finish(output)?;
        assert_eq!(exit, Some(0), "exit code for {count}: {stderr}");
        assert!(
            stdout.contains("stop: instruction limit"),
            "stop for {count}: {stdout}"
        );
        assert!(
            stdout.contains(&format!("mmio writes: {count} retained, 16 displayed")),
            "retained writes for {count}: {stdout}"
        );
        assert!(
            stdout.contains("events truncated: false"),
            "event flag for {count}: {stdout}"
        );
        assert!(
            stdout.contains("access log truncated: false"),
            "access flag for {count}: {stdout}"
        );
        assert!(
            stdout.contains("page limit reached: false"),
            "page flag for {count}: {stdout}"
        );
    }
    Ok(())
}

#[test]
fn mcu_run_reports_event_log_above_cap() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut code = vec![MMIO_BASE_MOVE];
    code.extend(std::iter::repeat_n(MMIO_STORE, 1025));
    code.push(BRANCH_SELF);
    let path = write_deck(dir.path(), "events-1025.bin", &code)?;
    let output = run_mcu_run(
        &path,
        &["--probe", "--policy", "modeled", "--instructions", "1026"],
    )?;
    let (exit, stdout, stderr) = finish(output)?;
    assert_eq!(exit, Some(1), "above cap exit code: {stderr}");
    assert!(
        stdout.contains("stop: instruction limit"),
        "above cap stop: {stdout}"
    );
    assert!(
        stdout.contains("mmio writes: 1024 retained, 16 displayed"),
        "retained writes: {stdout}"
    );
    assert_eq!(listed(&stdout), 16, "displayed writes: {stdout}");
    assert!(
        stdout.contains("events truncated: true"),
        "event flag: {stdout}"
    );
    assert!(
        stderr.contains("events_truncated=true"),
        "error flag: {stderr}"
    );
    Ok(())
}

#[test]
fn mcu_run_reports_access_log_below_and_at_cap() -> TestResult {
    let dir = tempfile::tempdir()?;
    for count in [255_usize, 256] {
        let mut code = vec![UNMAPPED_BASE_MOVE];
        for _ in 0..count {
            code.push(UNMAPPED_LOAD);
            code.push(PAGE_STEP);
        }
        code.push(BRANCH_SELF);
        let path = write_deck(dir.path(), &format!("access-{count}.bin"), &code)?;
        let instructions = (1 + 2 * count).to_string();
        let output = run_mcu_run(
            &path,
            &[
                "--probe",
                "--policy",
                "exploratory",
                "--instructions",
                instructions.as_str(),
            ],
        )?;
        let (exit, stdout, stderr) = finish(output)?;
        assert_eq!(exit, Some(0), "exit code for {count}: {stderr}");
        assert!(
            stdout.contains("stop: instruction limit"),
            "stop for {count}: {stdout}"
        );
        assert!(
            stdout.contains(&format!(
                "unmapped accesses: {count} retained, 16 displayed"
            )),
            "retained accesses for {count}: {stdout}"
        );
        assert!(
            stdout.contains("access log truncated: false"),
            "access flag for {count}: {stdout}"
        );
        assert!(
            stdout.contains("page limit reached: false"),
            "page flag for {count}: {stdout}"
        );
        assert!(
            stdout.contains(&format!("mapped pages this run: {count}")),
            "mapped run for {count}: {stdout}"
        );
        assert!(
            stdout.contains(&format!("mapped pages total: {count}")),
            "mapped total for {count}: {stdout}"
        );
        assert!(
            stdout.contains("fault: none"),
            "fault for {count}: {stdout}"
        );
    }
    Ok(())
}

#[test]
fn mcu_run_reports_access_log_above_cap() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut code = vec![UNMAPPED_BASE_MOVE];
    for _ in 0..257 {
        code.push(UNMAPPED_LOAD);
        code.push(PAGE_STEP);
    }
    code.push(BRANCH_SELF);
    let path = write_deck(dir.path(), "access-257.bin", &code)?;
    let output = run_mcu_run(
        &path,
        &[
            "--probe",
            "--policy",
            "exploratory",
            "--instructions",
            "515",
        ],
    )?;
    let (exit, stdout, stderr) = finish(output)?;
    assert_eq!(exit, Some(1), "above cap exit code: {stderr}");
    assert!(
        stdout.contains("stop: address without memory"),
        "above cap stop: {stdout}"
    );
    assert!(
        stdout.contains("unmapped accesses: 256 retained, 16 displayed"),
        "retained accesses: {stdout}"
    );
    assert_eq!(listed(&stdout), 16, "displayed accesses: {stdout}");
    assert!(
        stdout.contains("access log truncated: true"),
        "access flag: {stdout}"
    );
    assert!(
        stdout.contains("page limit reached: true"),
        "page flag: {stdout}"
    );
    assert!(
        stdout.contains("mapped pages this run: 256"),
        "mapped run: {stdout}"
    );
    assert!(
        stdout.contains("mapped pages total: 256"),
        "mapped total: {stdout}"
    );
    assert!(
        stdout.contains("fault: 0x30100000 size 4 read"),
        "fault: {stdout}"
    );
    assert!(
        stderr.contains("access_log_truncated=true"),
        "error access flag: {stderr}"
    );
    assert!(
        stderr.contains("page_limit_reached=true"),
        "error page flag: {stderr}"
    );
    Ok(())
}

#[test]
fn mcu_run_reports_truncation_with_early_stop() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut code = vec![MMIO_BASE_MOVE];
    code.extend(std::iter::repeat_n(MMIO_STORE, 1025));
    code.push(0xE3A0_3203);
    code.push(0xE593_2000);
    code.push(BRANCH_SELF);
    let path = write_deck(dir.path(), "early.bin", &code)?;
    let output = run_mcu_run(
        &path,
        &["--probe", "--policy", "modeled", "--instructions", "1028"],
    )?;
    let (exit, stdout, stderr) = finish(output)?;
    assert_eq!(exit, Some(1), "early stop exit code: {stderr}");
    assert!(
        stdout.contains("stop: address without memory"),
        "early stop: {stdout}"
    );
    assert!(
        stdout.contains("events truncated: true"),
        "event truncation: {stdout}"
    );
    assert!(
        stdout.contains("access log truncated: false"),
        "access flag: {stdout}"
    );
    assert!(
        stdout.contains("fault: 0x30000000 size 4 read"),
        "fault: {stdout}"
    );
    assert!(
        stderr.contains("events_truncated=true"),
        "error flag: {stderr}"
    );
    Ok(())
}

#[test]
fn mcu_run_uses_requested_instruction_budget() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = write_deck(dir.path(), "budget.bin", &[MMIO_BASE_MOVE, BRANCH_SELF])?;
    let output = run_mcu_run(
        &path,
        &["--probe", "--policy", "strict", "--instructions", "100001"],
    )?;
    let (exit, stdout, stderr) = finish(output)?;
    assert_eq!(exit, Some(0), "budget exit code: {stderr}");
    assert!(
        stdout.contains("stop: instruction limit"),
        "budget stop: {stdout}"
    );
    assert!(
        stdout.contains("instructions: 100001"),
        "budget count: {stdout}"
    );
    Ok(())
}

#[test]
fn mcu_run_reports_loaded_payload_and_zero_filled_ranges() -> TestResult {
    let dir = tempfile::tempdir()?;
    let code = [MMIO_BASE_MOVE, BRANCH_SELF];
    let probe_path = write_deck(dir.path(), "probe.bin", &code)?;
    let ram_path = dir.path().join("ram.bin");
    fs::write(&ram_path, deck_image(RAM_ENTRY, &code))?;
    let probe = run_mcu_run(
        &probe_path,
        &["--probe", "--policy", "strict", "--instructions", "1"],
    )?;
    let (probe_exit, probe_stdout, probe_stderr) = finish(probe)?;
    assert_eq!(probe_exit, Some(0), "probe exit code: {probe_stderr}");
    assert!(
        probe_stdout.contains(
            "memory map: load 0x00000000, memory 0x2000000, low 0x0, stack 0x01ff0000, mmio base 0x40000000, mmio size 0x100000"
        ),
        "probe map: {probe_stdout}"
    );
    assert!(
        probe_stdout.contains("policy: strict"),
        "probe policy: {probe_stdout}"
    );
    assert!(
        probe_stdout.contains(
            "loaded payload: deck image offset 0x270, length 0x100008, guest base 0x00000000"
        ),
        "probe payload: {probe_stdout}"
    );
    assert!(
        probe_stdout.contains("zero-filled range: 0x00100008..0x02000000"),
        "probe zero fill: {probe_stdout}"
    );
    assert_eq!(
        probe_stdout.matches("zero-filled range").count(),
        1,
        "no other memory: {probe_stdout}"
    );
    assert!(
        probe_stdout.contains("pc: 0x00100004"),
        "one instruction from the reset address: {probe_stdout}"
    );
    let ram = run_mcu_run(&ram_path, &["--policy", "strict", "--instructions", "1"])?;
    let (ram_exit, ram_stdout, ram_stderr) = finish(ram)?;
    assert_eq!(ram_exit, Some(0), "ram exit code: {ram_stderr}");
    assert!(
        ram_stdout.contains("pc: 0xc0100004"),
        "one instruction from the reset address: {ram_stdout}"
    );
    assert!(
        ram_stdout.contains(
            "memory map: load 0xc0000000, memory 0x4000000, low 0x1000000, stack 0x00fffff0, mmio base 0x40000000, mmio size 0x100000"
        ),
        "ram map: {ram_stdout}"
    );
    assert!(
        ram_stdout.contains(
            "loaded payload: deck image offset 0x270, length 0x100008, guest base 0xc0000000"
        ),
        "ram payload: {ram_stdout}"
    );
    assert!(
        ram_stdout.contains("zero-filled range: 0x00000000..0x01000000"),
        "ram low zero fill: {ram_stdout}"
    );
    assert!(
        ram_stdout.contains("zero-filled range: 0xc0100008..0xc4000000"),
        "ram high zero fill: {ram_stdout}"
    );
    Ok(())
}
