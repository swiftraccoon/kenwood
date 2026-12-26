//! Where `radio` and `mcu-run` find their firmware. All files are made up.

use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

use clap as _;
use cli_console::Exit;
use cli_console::testing::final_error;
use durable_file as _;
use kenwood_transport as _;
use tempfile::TempDir;
use tmd750_emu as _;
use tmd750_fw::release::FirmwareVersion;
use tmd750_fw::testing::Release;
use tokio as _;

mod common;
use common::{cli, finish};

type TestResult = Result<(), Box<dyn Error>>;

const RELEASE: &str = "TMD750_V102_RELEASE";
const ARCHIVE: &str = "TMD750_V103_ZIP";
const MASK: (&str, &str) = ("TMD750_V103_PREFIX_MASK", "0123456789abcdef");
const KEY: (&str, &str) = (
    "TMD750_V103_KEY",
    "00112233445566778899aabbccddeeff102132435465768798a9bacbdcedfe0f",
);

/// A directory with `release.bin` of firmware 1.02, its deck image `deck.bin`,
/// its root filesystem `rootfs.img`, and `update.zip` of firmware 1.03.
fn files() -> Result<TempDir, Box<dyn Error>> {
    let directory = TempDir::new()?;
    let release = Release::new(FirmwareVersion::V102);
    let update = Release::new(FirmwareVersion::V103);
    for (name, content) in [
        ("release.bin", release.file()),
        ("deck.bin", release.deck_image()),
        ("rootfs.img", release.rootfs),
        (
            "update.zip",
            update.archive(MASK.1.parse()?, KEY.1.parse()?),
        ),
    ] {
        fs::write(directory.path().join(name), content)?;
    }
    Ok(directory)
}

fn command(directory: &Path, arguments: &[&str]) -> Command {
    let mut command = cli();
    let _command = command.current_dir(directory).args(arguments);
    command
}

/// The error of a command that prints nothing else.
fn failure(command: &mut Command) -> Result<String, Box<dyn Error>> {
    Ok(final_error(&command.output()?, Exit::Failure)?)
}

/// What `mcu-run` tells about the firmware when it runs one instruction.
fn loaded(command: &mut Command) -> Result<String, Box<dyn Error>> {
    let (code, stdout, stderr) = finish(command.args(["--instructions", "1"]).output()?)?;
    assert_eq!(code, Some(0), "it runs: {stderr}");
    let line = stdout
        .lines()
        .find_map(|line| line.strip_prefix("loaded payload: "));
    Ok(line.ok_or("no line about the firmware")?.to_owned())
}

#[test]
fn the_content_tells_what_a_firmware_file_is() -> TestResult {
    let files = files()?;
    let release = Release::new(FirmwareVersion::V102).panel_image().len() + 0x270;
    // The deck image follows the encrypted panel image, which ends with 1 to 16
    // bytes of padding.
    let update = Release::new(FirmwareVersion::V103).panel_image().len();
    let update = (update / 16 + 1) * 16 + 0x270;
    for (file, variable, expected) in [
        (
            "release.bin",
            Some(RELEASE),
            format!("release offset {release:#x}"),
        ),
        (
            "update.zip",
            Some(ARCHIVE),
            format!("update archive offset {update:#x}"),
        ),
        ("deck.bin", None, "deck image offset 0x270".to_owned()),
    ] {
        let expected = format!("{expected}, length 0x168, guest base 0xc0000000");
        let mut named = command(files.path(), &["mcu-run", "--firmware", file]);
        assert_eq!(
            loaded(named.envs([MASK, KEY]))?,
            expected,
            "--firmware {file}"
        );
        if let Some(variable) = variable {
            let version = if variable == RELEASE { "v102" } else { "v103" };
            let mut configured = command(files.path(), &["mcu-run", "--version", version]);
            let _command = configured.envs([MASK, KEY]).env(variable, file);
            assert_eq!(loaded(&mut configured)?, expected, "{variable}={file}");
        }
    }
    let mut default = command(files.path(), &["mcu-run"]);
    let line = loaded(
        default
            .env(RELEASE, "release.bin")
            .env(ARCHIVE, "update.zip"),
    )?;
    assert!(
        line.starts_with("release "),
        "1.02 without an option: {line}"
    );
    Ok(())
}

#[test]
fn a_command_names_the_variable_that_it_needs() -> TestResult {
    let files = files()?;
    for name in ["radio", "mcu-run"] {
        for (arguments, variables, missing) in [
            (&[][..], &[][..], RELEASE),
            (&["--version", "v102"], &[], RELEASE),
            (&["--version", "v103"], &[], ARCHIVE),
            (&["--firmware", "update.zip"], &[KEY], MASK.0),
            (&["--firmware", "update.zip"], &[MASK], KEY.0),
            (
                &["--version", "v103"],
                &[(ARCHIVE, "update.zip"), MASK],
                KEY.0,
            ),
        ] {
            let mut command = command(files.path(), &[&[name], arguments].concat());
            let error = failure(command.envs(variables.iter().copied()))?;
            let mut expected = format!("set {missing} in the environment or in the .env file");
            if [RELEASE, ARCHIVE].contains(&missing) {
                expected.push_str(", or name the file with --firmware");
            }
            assert_eq!(error, expected, "{name} {arguments:?}");
        }
    }
    Ok(())
}

#[test]
fn a_wrong_mask_or_key_is_named_but_not_shown() -> TestResult {
    let files = files()?;
    let wrong_key = KEY.1.replace("00", "01");
    for (mask, key, expected) in [
        (
            "0123456789abcdee",
            KEY.1,
            "TMD750_V103_PREFIX_MASK: the mask",
        ),
        ("0123456789abcd", KEY.1, "TMD750_V103_PREFIX_MASK: "),
        (MASK.1, &wrong_key, "TMD750_V103_KEY: the key"),
        (
            MASK.1,
            "00112233445566778899aabbccddeeff",
            "TMD750_V103_KEY: ",
        ),
    ] {
        let mut command = command(files.path(), &["radio", "--firmware", "update.zip", "ID"]);
        let error = failure(command.env(MASK.0, mask).env(KEY.0, key))?;
        assert!(error.starts_with(expected), "expected {expected}: {error}");
        assert!(
            ["0123", "abcd", "2233", "eeff"]
                .iter()
                .all(|part| !error.contains(part)),
            "no part of the mask or the key: {error}"
        );
    }
    Ok(())
}

#[test]
fn a_file_without_the_firmware_is_refused() -> TestResult {
    let files = files()?;
    let missing = "rootfs.img: there is no deck image in this root filesystem image";
    let other = "update.zip has another firmware version";
    for (arguments, variables, expected) in [
        (&["radio", "--firmware", "rootfs.img"][..], &[][..], missing),
        (&["mcu-run"], &[(RELEASE, "rootfs.img")], missing),
        (
            &["radio"],
            &[(RELEASE, "update.zip"), MASK, KEY],
            &format!("{RELEASE}: {other}"),
        ),
        (
            &["mcu-run", "--version", "v103"],
            &[(ARCHIVE, "release.bin")],
            &format!("{ARCHIVE}: release.bin has another firmware version"),
        ),
    ] {
        let mut command = command(files.path(), arguments);
        let error = failure(command.envs(variables.iter().copied()))?;
        assert_eq!(error, expected, "{arguments:?}");
    }
    let output = command(
        files.path(),
        &["radio", "--firmware", "deck.bin", "--version", "v102"],
    )
    .output()?;
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(2), "the file has a version already: {stderr}");
    Ok(())
}

#[test]
fn variables_are_read_only_for_what_is_missing() -> TestResult {
    let files = files()?;
    fs::write(files.path().join(".env"), "not a line of such a file")?;
    let run = ["mcu-run", "--firmware", "deck.bin"];
    let _line = loaded(&mut command(files.path(), &run))?;
    let missing = [&["--env", "missing"][..], &run].concat();
    let _line = loaded(&mut command(files.path(), &missing))?;
    let plan = ["--env", "missing", "head-plan", "--workdir", "work"];
    let (code, _stdout, stderr) = finish(command(files.path(), &plan).output()?)?;
    assert_eq!(code, Some(0), "a plan needs no firmware: {stderr}");

    let error = failure(&mut command(files.path(), &["mcu-run"]))?;
    assert!(error.starts_with("line 1 of .env: "), "the file: {error}");
    let error = failure(&mut command(files.path(), &["--env", "missing", "mcu-run"]))?;
    assert!(error.starts_with("cannot read missing: "), "none: {error}");
    Ok(())
}
