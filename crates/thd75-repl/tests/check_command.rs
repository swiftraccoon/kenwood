//! Runs of the program that select no radio.

use std::process::{Command, Output};

use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};

#[cfg(unix)]
use rustix as _;
use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_thd75 as _,
    kenwood_transport as _, kiss_link as _, kiss_tnc as _, mmdvm as _, mmdvm_core as _,
    nmea_codec as _, proptest as _, time as _, tokio as _, tracing as _,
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
        &["--script", "commands.txt", "status"],
        &["--script", "commands.txt", "profile", "list"],
        &["--diagnose", "check"],
        &["profile", "nosuch"],
        &["profile", "inspect", "nosuch"],
        &["profile", "apply", "home"],
        &["profile", "import", "home", "absent.bin", "nosuch"],
        &["profile", "import", "home", "absent.bin", "beep", "beep"],
        &["backup", "plan", "absent.bin", "nosuch"],
        &["backup", "plan", "absent.bin", "apply"],
        &["backup", "plan", "absent.bin", "edit", "1000", "group=2"],
        &["backup", "plan", "absent.bin", "edit", "42", "nosuch=2"],
        // The port of these does not exist, so the command is read before it.
        &["--port", "/absent", "profile", "save", "home", "nosuch"],
        &["--port", "/absent", "profile", "preview", "nosuch"],
        &["--port", "/absent", "--set-gateway-off", "status"],
        &[
            "--port",
            "/absent",
            "--set-gateway-off",
            "--script",
            "commands.txt",
        ],
        &[
            "--port",
            "/absent",
            "--set-gateway-off",
            "--exit-terminal-mode",
        ],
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
        let _message = final_error(&repl(arguments)?, Exit::Usage)
            .map_err(|error| format!("{arguments:?}: {error}"))?;
    }
    Ok(())
}

/// The program cannot open this port, so a message about the command shows that
/// it did not try to.
#[test]
fn a_wrong_command_is_refused_before_a_radio_is_opened() -> TestResult {
    for (command, expected) in [
        (
            "nonsense",
            r#"unknown command "nonsense". help lists the commands."#,
        ),
        (
            "squelch a 99",
            r#"invalid squelch level "99". Use a number from 0 to 6."#,
        ),
        ("freq c", r#"invalid band "c". Use a or b."#),
        (
            "tune b",
            "this is not how tune is written.\nSyntax: tune <a or b> <megahertz>\n",
        ),
        ("tune b 446.100 dirct", "this is not how tune is written.\n"),
        ("mode a xyz", "unknown mode: xyz\nValid modes: fm, nfm, "),
        (
            "monitor 0",
            "this is not how monitor is written.\nSyntax: monitor [seconds]",
        ),
        ("health watch", "this is not how health is written.\n"),
        ("id extra", "id takes no more words."),
        (
            "lock",
            "no command can show or set the key lock. Use the radio itself.",
        ),
        ("aprs", "this is not how aprs is written.\n"),
        (
            "aprs start N0,CALL a",
            r#"invalid station address "N0,CALL": "#,
        ),
        (
            "channel nosuch",
            r#"there is no channel operation "nosuch""#,
        ),
        (
            "channel snapshot now.d75",
            "The name of a backup must end with .bin.",
        ),
        ("profile save home nosuch", "a profile has no such setting"),
        (
            "profile preview nosuch",
            "the profiles are called home, mobile, travel and emergency",
        ),
        (
            "help nosuch",
            r#"no help about "nosuch". help lists the commands."#,
        ),
    ] {
        let output = repl(&["--port", "/absent", command])?;
        let error =
            final_error(&output, Exit::Usage).map_err(|error| format!("{command}: {error}"))?;
        assert!(error.starts_with(expected), "{command}: {error}");
    }
    Ok(())
}

/// Such a command follows another one, or changes how the session goes on.
#[test]
fn a_command_that_needs_a_session_does_not_run_alone() -> TestResult {
    for (command, name) in [
        ("last 5", "last"),
        ("verbose off", "verbose"),
        ("quiet", "quiet"),
        ("confirm off", "confirm"),
        ("aprs start N0CALL a", "aprs start"),
        ("tune restore", "tune restore"),
        ("tune accept", "tune accept"),
        ("channel apply", "channel apply"),
        ("channel rollback", "channel rollback"),
        ("channel load now.bin", "channel load"),
        ("channel edit 42 name=X", "channel edit"),
        ("profile apply home", "profile apply"),
        ("profile rollback", "profile rollback"),
    ] {
        let output = repl(&["--port", "/absent", command])?;
        let error =
            final_error(&output, Exit::Usage).map_err(|error| format!("{command}: {error}"))?;
        assert_eq!(
            error,
            format!(
                "{name} works only in a session.\n\
                 Start thd75-repl without a command, or with --script."
            ),
            "{command}"
        );
    }
    Ok(())
}

#[test]
fn a_missing_backup_ends_with_1() -> TestResult {
    let plan = ["backup", "plan", "absent.bin", "edit", "42", "group=2"];
    let _message = final_error(&repl(&plan)?, Exit::Failure)?;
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
    let quit = help(&["quit"])?;
    assert!(quit.status.success(), "there is no session: {quit:?}");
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
