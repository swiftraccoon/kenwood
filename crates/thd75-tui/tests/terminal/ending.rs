//! Every end of the program, with a backup on the screen instead of a radio.

use std::path::Path;
use std::process::Command;

use cli_console::{Exit, Signal};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;

use crate::pseudo_terminal::{PROMPT, Program, PseudoTerminal};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// What a terminal is told to do.
const SECOND_SCREEN: &str = "\x1b[?1049h";
const FIRST_SCREEN: &str = "\x1b[?1049l";
const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";

/// Start the program with a backup, and wait until its screen is there.
fn show_backup(directory: &Path, terminal: &mut PseudoTerminal) -> TestResult<Program> {
    let backup = directory.join("mine.bin");
    std::fs::write(&backup, vec![0; TOTAL_SIZE])?;
    let program = terminal.start(
        Command::new(env!("CARGO_BIN_EXE_thd75-tui"))
            .current_dir(directory)
            .env("HOME", directory)
            .env_remove("RUST_LOG")
            .arg("--offline")
            .arg(backup),
    )?;
    terminal.wait_for_text(SECOND_SCREEN)?;
    terminal.wait_for_text("Offline")?;
    Ok(program)
}

/// End the program, and compare the terminal with what it was before.
fn check_end(
    end: impl FnOnce(&mut PseudoTerminal, &Program) -> std::io::Result<()>,
    exit: Exit,
    last_words: &str,
) -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut terminal = PseudoTerminal::open()?;
    let modes = terminal.modes()?;
    let mut program = show_backup(directory.path(), &mut terminal)?;
    assert_ne!(terminal.modes()?, modes, "the program reads single keys");

    end(&mut terminal, &program)?;
    let status = terminal.wait_for_end(&mut program)?;
    assert_eq!(status.code(), Some(exit.code().into()), "{status}");
    assert_eq!(terminal.modes()?, modes, "echo, whole lines and the rest");

    let written = terminal.prompt()?;
    assert!(
        written.rfind(SHOW_CURSOR) > written.rfind(HIDE_CURSOR),
        "the cursor stays hidden: {written:?}"
    );
    let (_picture, below) = written
        .rsplit_once(FIRST_SCREEN)
        .ok_or("the second screen stays")?;
    // With whole lines, the terminal adds the carriage return.
    let expected = last_words.replace('\n', "\r\n") + PROMPT;
    assert_eq!(below, expected, "what the first screen shows");
    Ok(())
}

#[test]
fn a_key_leaves_the_terminal_as_it_was() -> TestResult {
    let ctrl_c = "\x03";
    for key in ["q", ctrl_c] {
        check_end(|terminal, _program| terminal.press(key), Exit::Success, "")
            .map_err(|error| format!("{key:?}: {error}"))?;
    }
    Ok(())
}

#[test]
fn a_signal_leaves_the_terminal_as_it_was() -> TestResult {
    for signal in [Signal::Terminate, Signal::Hangup, Signal::Interrupt] {
        check_end(
            |_terminal, program| program.send(signal),
            Exit::Signal(signal),
            &format!("Ended by a signal: {signal}.\n"),
        )
        .map_err(|error| format!("{signal}: {error}"))?;
    }
    Ok(())
}

/// The window was closed. The terminal can be neither read nor written, and not
/// every program gets a signal then, for example one in another session.
#[test]
fn the_program_does_not_outlive_its_terminal() -> TestResult {
    for signal in [Some(Signal::Hangup), None] {
        let directory = tempfile::tempdir()?;
        let mut terminal = PseudoTerminal::open()?;
        let mut program = show_backup(directory.path(), &mut terminal)?;
        drop(terminal);
        if let Some(signal) = signal {
            program.send(signal)?;
        }
        let status = program
            .wait_for_end()
            .map_err(|error| format!("{signal:?}: {error}"))?;
        // Nobody reads why it ends, so it fails. The signal can be faster than the
        // end of the terminal. A panic has another code.
        let exits = [Exit::Failure, Exit::Signal(Signal::Hangup)];
        assert!(
            exits
                .map(|exit| Some(exit.code().into()))
                .contains(&status.code()),
            "{signal:?}: {status}"
        );
    }
    Ok(())
}
