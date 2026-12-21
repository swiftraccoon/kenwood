//! The `radio` subcommand with a small made-up program in place of the
//! firmware.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use clap as _;
use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};
use durable_file as _;
use kenwood_transport as _;
use tmd750_emu::radio::Storage;
use tmd750_fw as _;
use tokio as _;

mod common;
use common::{cli, finish};
// The program answers `?` with how often it has started before, a count of
// ticks and the letter U. `?E` makes the radio start again.
#[path = "../../tmd750-emu/src/radio/test_image.rs"]
mod test_image;
use test_image::{ANSWERING, release};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Lengths of the sections in a deck image.
const LENGTHS: [usize; 3] = [0x1000, 0x100, 0x100];

/// An instruction that no processor has.
const UNDEFINED: u32 = 0xE7F0_00F0;

fn write_image(dir: &Path, program: &[u32]) -> std::io::Result<PathBuf> {
    let path = dir.join("deck.bin");
    fs::write(&path, release(LENGTHS, program).deck_image())?;
    Ok(path)
}

/// Run the subcommand with this standard input.
fn radio(image: &Path, args: &[&str], input: &str) -> std::io::Result<Output> {
    let mut child = cli()
        .args(["radio", "--firmware"])
        .arg(image)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A radio that has its commands already does not read them.
        let _refused = stdin.write_all(input.as_bytes());
    }
    child.wait_with_output()
}

/// The lines that a successful run has printed.
fn answers(output: Output) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let (code, stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(0), "exit code: {stderr}");
    Ok(stdout.lines().map(str::to_owned).collect())
}

/// The message of a run that has failed with this code.
fn failure(output: Output, expected: i32) -> Result<String, Box<dyn std::error::Error>> {
    let (code, _stdout, stderr) = finish(output)?;
    assert_eq!(code, Some(expected), "exit code: {stderr}");
    Ok(stderr)
}

/// Whether this is the program's answer after `starts` earlier starts.
fn is_answer(line: Option<&String>, starts: u8) -> bool {
    line.is_some_and(|line| line.starts_with(&format!("?: \\x{starts:02x}")) && line.ends_with('U'))
}

#[test]
fn each_answer_follows_its_command() -> TestResult {
    let dir = tempfile::tempdir()?;
    let image = write_image(dir.path(), &ANSWERING)?;
    let from_arguments = answers(radio(&image, &["?", "X 1", "?"], "")?)?;
    let [first, silent, last] = from_arguments.as_slice() else {
        return Err(format!("{from_arguments:?}").into());
    };
    assert!(is_answer(Some(first), 0), "answered: {first}");
    assert_eq!(silent, "X 1: no answer", "the program knows no X");
    assert!(is_answer(Some(last), 0), "answered: {last}");
    let from_input = answers(radio(&image, &[], "?\n\nX 1\r\n?")?)?;
    assert_eq!(from_input, from_arguments, "the same lines and times");
    Ok(())
}

#[test]
fn a_release_holds_the_image() -> TestResult {
    let dir = tempfile::tempdir()?;
    // As long as the sections of firmware 1.02.
    let release = release([0x28_0000, 0x10_0000, 0xC0_0000], &ANSWERING);
    fs::write(dir.path().join("release"), release.file())?;
    let output = cli()
        .env("TMD750_V102_RELEASE", "release")
        .current_dir(dir.path())
        .args(["radio", "?"])
        .output()?;
    let lines = answers(output)?;
    assert!(is_answer(lines.first(), 0), "answered: {lines:?}");
    Ok(())
}

#[test]
fn a_new_start_is_waited_for() -> TestResult {
    let dir = tempfile::tempdir()?;
    let image = write_image(dir.path(), &ANSWERING)?;
    let lines = answers(radio(&image, &["?", "?E", "?"], "")?)?;
    assert_eq!(lines.len(), 3, "one line for each: {lines:?}");
    assert!(is_answer(lines.first(), 0), "before: {lines:?}");
    assert_eq!(
        lines.get(1).map(String::as_str),
        Some("?E: the radio has started again"),
        "the connection has ended"
    );
    assert!(is_answer(lines.get(2), 1), "afterwards: {lines:?}");
    Ok(())
}

#[test]
fn a_storage_goes_on_where_it_ended() -> TestResult {
    let dir = tempfile::tempdir()?;
    let image = write_image(dir.path(), &ANSWERING)?;
    let storage = dir.path().join("radio.bin");
    let path = storage.to_str().ok_or("a path that is no text")?;
    for starts in 0..3 {
        let lines = answers(radio(&image, &["--storage", path, "?"], "")?)?;
        assert!(is_answer(lines.first(), starts), "run {starts}: {lines:?}");
    }
    let stored = Storage::from_bytes(&fs::read(&storage)?)?;
    assert_ne!(stored, Storage::new(), "it holds the count");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let mode = fs::metadata(&storage)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "it can hold passwords");
    }
    // Without the file every radio is new.
    let lines = answers(radio(&image, &["?"], "")?)?;
    assert!(is_answer(lines.first(), 0), "a new radio: {lines:?}");

    // What fails on the way leaves the file as it is.
    let refused = radio(&image, &["--storage", path], "?\n?\u{e9}\n")?;
    let answered = String::from_utf8_lossy(&refused.stdout).lines().count();
    assert_eq!(answered, 1, "the first command was carried out");
    let message = failure(refused, 1)?;
    assert!(message.contains("line 2"), "where it is: {message}");
    let after = Storage::from_bytes(&fs::read(&storage)?)?;
    assert_eq!(after, stored, "unchanged");
    Ok(())
}

#[test]
fn failures_name_their_reason() -> TestResult {
    let dir = tempfile::tempdir()?;
    let image = write_image(dir.path(), &ANSWERING)?;
    for command in ["", "ID\r", "\u{e9}"] {
        let message = failure(radio(&image, &[command], "")?, 2)?;
        assert!(message.contains("printable ASCII"), "{message}");
    }
    let missing = dir.path().join("missing.bin");
    let message = failure(radio(&missing, &["?"], "")?, 1)?;
    assert!(message.contains("missing.bin"), "no image: {message}");
    let short = dir.path().join("short.bin");
    fs::write(&short, "short")?;
    let path = short.to_str().ok_or("a path that is no text")?;
    let message = failure(radio(&image, &["--storage", path, "?"], "")?, 1)?;
    assert!(
        message.contains("short.bin") && message.contains("35090432 bytes, not 5"),
        "no storage: {message}"
    );
    assert_eq!(fs::read(&short)?, b"short", "unchanged");
    let broken = write_image(dir.path(), &[UNDEFINED])?;
    let message = failure(radio(&broken, &["?"], "")?, 1)?;
    assert!(message.contains("has stopped"), "no program: {message}");
    Ok(())
}

#[test]
fn a_closed_output_ends_the_run() -> TestResult {
    let dir = tempfile::tempdir()?;
    let image = write_image(dir.path(), &ANSWERING)?;
    let storage = dir.path().join("radio.bin");
    let output = cli()
        .args(["radio", "--firmware"])
        .arg(&image)
        .arg("--storage")
        .arg(&storage)
        .arg("?")
        .stdout(closed_pipe()?)
        .output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    assert!(!storage.exists(), "a run that fails stores nothing");
    Ok(())
}
