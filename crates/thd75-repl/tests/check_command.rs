//! Runs of the program that select no radio.

use std::process::{Command, Output};

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_thd75 as _,
    kenwood_transport as _, kiss_link as _, kiss_tnc as _, mmdvm as _, nmea_codec as _,
    proptest as _, rustyline as _, time as _, tokio as _, tracing as _,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn repl(arguments: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(arguments)
        .output()
}

#[test]
fn check_subcommand_exits_zero() -> TestResult {
    let output = repl(&["check"])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "check command exited with failure.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("8 line rules passed; 6 rules require separate tests."),
        "expected evaluated and separate rule counts.\nstdout:\n{stdout}"
    );
    Ok(())
}

#[test]
fn check_subcommand_does_not_claim_unevaluated_rules_passed() -> TestResult {
    let output = repl(&["check"])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let count = stdout
        .matches("not evaluated; separate tests required.")
        .count();
    assert_eq!(count, 6, "unevaluated rules must be explicit: {stdout}");
    assert!(!stdout.contains("All 14 rules passed"), "{stdout}");
    assert!(
        !stdout.contains("Reference:"),
        "no external certification is evaluated: {stdout}"
    );
    Ok(())
}

#[test]
fn each_time_option_puts_the_time_before_every_line() -> TestResult {
    for options in [
        &["--timestamps"][..],
        &["--local-time"],
        &["--utc-offset", "+05:30"],
        &["--utc-offset", "-08:00"],
        &["--utc-offset=-0800"],
    ] {
        let output = repl(&[options, &["check"]].concat())?;
        assert!(output.status.success(), "{options:?}: {output:?}");
        for line in String::from_utf8(output.stdout)?.lines() {
            assert!(
                line.starts_with('[') && line.as_bytes().get(9) == Some(&b']'),
                "{options:?} left out the time: {line}"
            );
            assert!(line.len() <= 80, "{options:?} made a long line: {line}");
        }
    }
    Ok(())
}

#[test]
fn a_wrong_command_line_ends_with_2() -> TestResult {
    for arguments in [
        &["--unknown"][..],
        &["--utc-offset", "+25"],
        &["--port-interface", "usb"],
        &["--diagnose", "--set-gateway-off"],
        &["--script", "commands.txt", "profile", "list"],
        // No radio is opened at this port if one of these commands is accepted.
        &["--port", "/absent", "dstar", "start"],
        &["--port", "/absent", "dstar", "start", "N0,CALL"],
        &[
            "--port",
            "/absent",
            "--set-gateway-off",
            "dstar",
            "start",
            "N0CALL",
        ],
    ] {
        let _message = final_error(&repl(arguments)?, Exit::Usage)?;
    }
    Ok(())
}

#[test]
fn help_answers_without_a_radio() -> TestResult {
    // A session would fail, because it cannot open this port.
    let help = |words: &[&str]| repl(&[&["--port", "/absent"], words].concat());
    for (words, expected) in [
        (&["help"][..], "tune b 446.100: Change the frequency"),
        (&["?"], "tune b 446.100: Change the frequency"),
        (&["help", "tune"], "Syntax: tune <a or b> <megahertz>"),
        (&["HELP SQ"], "Syntax: squelch <a or b> <0 through 6>"),
        (&["help", "all"], "Syntax: confirm [on or off]"),
    ] {
        let output = help(words)?;
        let text = String::from_utf8(output.stdout)?;
        assert!(output.status.success(), "{words:?}: {text}");
        assert!(
            text.contains(expected),
            "{words:?} lacks {expected:?}:\n{text}"
        );
    }
    let error = final_error(&help(&["help", "nosuch"])?, Exit::Failure)?;
    assert_eq!(error, r#"no help about "nosuch". help lists the commands."#);
    Ok(())
}

#[test]
fn a_script_that_cannot_be_read_is_named() -> TestResult {
    let output = repl(&["--port", "/absent", "--script", "missing.txt"])?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(
        error.starts_with("Cannot read script missing.txt: "),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_closed_output_is_a_failure_and_no_panic() -> TestResult {
    for argument in ["check", "--help"] {
        let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
            .arg(argument)
            .stdout(closed_pipe()?)
            .output()?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(
            error.starts_with("stdout output failed: "),
            "{argument}: {error}"
        );
    }
    Ok(())
}
