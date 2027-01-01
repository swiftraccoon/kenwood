//! Runs of the program that open no radio, audio device or network connection.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Output};

use cli_console::Exit;
use cli_console::accessibility::check_output;
use cli_console::testing::{closed_pipe, final_error};
use dstar_gateway_core::{Callsign, DstarHeader, HeaderFlags, Suffix, VoiceFrame};

use {
    checked_newtype as _, cpal as _, dstar_gateway as _, if_dsp as _, kenwood_thd75 as _,
    kenwood_transport as _, mbelib_rs as _, mmdvm as _, mmdvm_core as _, thd75_listen as _,
    tokio as _,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn listen(arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_thd75-listen"));
    let _arguments = command.args(arguments);
    command
}

/// Lines on stderr, which follow the rules for a screen reader.
fn messages(output: &Output) -> Result<String, Box<dyn std::error::Error>> {
    let text = String::from_utf8(output.stderr.clone())?;
    check_output(&text)?;
    Ok(text)
}

/// Write a call of W1AW with four silent frames.
fn recording(directory: &tempfile::TempDir) -> std::io::Result<PathBuf> {
    let header = DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::EMPTY,
    };
    let mut bytes = header.encode().to_vec();
    for _ in 0..4 {
        bytes.extend_from_slice(&VoiceFrame::silence().ambe);
    }
    let path = directory.path().join("call.bin");
    std::fs::write(&path, bytes)?;
    Ok(path)
}

#[test]
fn the_help_comes_before_anything_is_opened() -> TestResult {
    for arguments in [
        &["--help"][..],
        &["-h"],
        &["--port", "missing", "--help"],
        &["--dstar-ref", "--help"],
        &["--unknown", "--help"],
    ] {
        let output = listen(arguments).output()?;
        assert_eq!(output.status.code(), Some(0), "{arguments:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{arguments:?}: {output:?}");
        let help = String::from_utf8(output.stdout)?;
        check_output(&help)?;
        for option in [
            "--port",
            "--freq",
            "--dstar-ref",
            "--dstar-list",
            "--dstar-file",
            "--dstar-bt",
            "--controls",
            "--history",
            "--help",
        ] {
            assert!(help.contains(option), "{arguments:?}: no {option}");
        }
    }
    Ok(())
}

/// Text of the system that has no Unicode characters for a part of it.
#[cfg(unix)]
fn not_unicode() -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(vec![b'a', 0xFF])
}

/// Text of the system that has no Unicode characters for a part of it.
#[cfg(windows)]
fn not_unicode() -> OsString {
    std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xD800])
}

#[test]
fn an_argument_that_is_not_unicode_ends_with_2() -> TestResult {
    for before in [&[][..], &["--port"], &["--dstar-file"]] {
        let output = listen(before).arg(not_unicode()).output()?;
        let message = final_error(&output, Exit::Usage)?;
        assert!(message.contains("not Unicode"), "{before:?}: {message}");
        let _messages = messages(&output)?;
    }
    Ok(())
}

#[test]
fn a_wrong_command_line_ends_with_2_before_anything_is_opened() -> TestResult {
    for arguments in [
        &["--unknown"][..],
        &["--port"],
        &["--freq"],
        &["--freq", "145.001"],
        &["--dstar-bt", "paired", "0"],
        &["--dstar-ref", "ref.example:20001"],
        &["--dstar-file"],
        &["--dstar-file", "call.bin", "--controls"],
        &["--dstar-list"],
        &["--dstar-list", "W1AW", "XRF"],
    ] {
        let output = listen(arguments).output()?;
        let message = final_error(&output, Exit::Usage)?;
        assert!(message.contains("--help"), "{arguments:?}: {message}");
        let _messages = messages(&output)?;
    }
    Ok(())
}

#[test]
fn a_refused_frequency_says_what_to_give_instead() -> TestResult {
    for (frequency, reason) in [
        (
            "145.001",
            "Use a multiple of 5 kilohertz, like 435.640 or 14.070.",
        ),
        (
            "1240",
            "Frequency out of range. Use 0.1 through 524 megahertz.",
        ),
        (
            "fast",
            "Not a frequency: \"fast\". Use megahertz, like 435.640.",
        ),
    ] {
        let output = listen(&["--freq", frequency]).output()?;
        let message = final_error(&output, Exit::Usage)?;
        assert!(
            message.contains(&format!("--freq: {reason}")),
            "{frequency}: {message}"
        );
        let _messages = messages(&output)?;
    }
    Ok(())
}

#[test]
fn a_recording_plays_to_stdout_and_reports_on_stderr() -> TestResult {
    let directory = tempfile::tempdir()?;
    let output = listen(&["--dstar-file"])
        .arg(recording(&directory)?)
        .arg("--history")
        .output()?;
    let messages = messages(&output)?;
    assert_eq!(output.status.code(), Some(0), "{messages}");
    assert_eq!(output.stdout.len(), 4 * 320, "20 ms of PCM for each frame");
    assert_eq!(
        messages.lines().collect::<Vec<_>>(),
        [
            "Receiving W1AW for CQCQCQ.",
            "Heard W1AW. 4 voice frames.",
            "Received 1 calls and 4 voice frames. Losses 0."
        ],
        "one call of four frames"
    );
    Ok(())
}

#[test]
fn a_recording_that_cannot_be_read_or_played_ends_with_1() -> TestResult {
    let directory = tempfile::tempdir()?;
    let missing = directory.path().join("missing.bin");
    let output = listen(&["--dstar-file"]).arg(missing).output()?;
    let _message = final_error(&output, Exit::Failure)?;
    let _messages = messages(&output)?;

    let output = listen(&["--dstar-file"])
        .arg(recording(&directory)?)
        .stdout(closed_pipe()?)
        .output()?;
    assert_eq!(output.status.code(), Some(1), "no player: {output:?}");
    let message = messages(&output)?;
    assert!(message.contains("\nError: "), "no player: {message}");
    assert!(!message.contains("panicked"), "no player: {message}");
    Ok(())
}
