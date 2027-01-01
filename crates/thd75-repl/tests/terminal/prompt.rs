//! Every end of a session that waits at its prompt.

use std::io;
use std::process::Command;

use cli_console::{Exit, Signal};

use crate::pseudo_terminal::{PROMPT, Program, PseudoTerminal};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A terminal hands over pasted text as one piece, or as if it was typed.
const PASTE_AS_ONE: &str = "\x1b[?2004h";
const PASTE_AS_TYPED: &str = "\x1b[?2004l";

/// A radio, what is entered, and the prompt that then waits.
type Mode = (&'static str, &'static str, &'static str);
const COMMANDS: Mode = ("silent", "", "d75> ");
const APRS: Mode = ("aprs", "aprs start N0CALL a\r", "aprs> ");

/// Start a session in a terminal of this kind, and wait for its prompt.
fn wait_at_prompt(terminal: &mut PseudoTerminal, kind: &str, mode: Mode) -> TestResult<Program> {
    let (radio, commands, prompt) = mode;
    let program = terminal.start(
        Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
            .args(["--yes", "--mock-radio", radio])
            .env("TERM", kind)
            .env_remove("RUST_LOG"),
    )?;
    terminal.wait_for_text("d75> ")?;
    terminal.press(commands)?;
    terminal.wait_for_text(prompt)?;
    Ok(program)
}

/// End a session at its prompt, and compare the terminal with what it was
/// before. Return everything that was written, which ends with `last_words`.
fn check_end(
    kind: &str,
    mode: Mode,
    end: impl FnOnce(&mut PseudoTerminal, &Program) -> io::Result<()>,
    exit: Exit,
    last_words: &str,
) -> TestResult<String> {
    let mut terminal = PseudoTerminal::open()?;
    let modes = terminal.modes()?;
    let mut program = wait_at_prompt(&mut terminal, kind, mode)?;

    end(&mut terminal, &program)?;
    let status = terminal.wait_for_end(&mut program)?;
    assert_eq!(status.code(), Some(exit.code().into()), "{status}");
    assert_eq!(terminal.modes()?, modes, "echo, whole lines and the rest");

    let written = terminal.prompt()?;
    assert_eq!(
        written.rfind(PASTE_AS_TYPED) > written.rfind(PASTE_AS_ONE),
        written.contains(PASTE_AS_ONE),
        "pasted text would arrive in an unusual form: {written:?}"
    );
    // With whole lines, the terminal adds the carriage return.
    let end = format!("\n{last_words}\n{PROMPT}").replace('\n', "\r\n");
    assert!(written.ends_with(&end), "missing {end:?} in {written:?}");
    Ok(written)
}

/// Like [`check_end`], in a usual terminal.
fn check_usual_end(
    mode: Mode,
    end: impl FnOnce(&mut PseudoTerminal, &Program) -> io::Result<()>,
    exit: Exit,
    last_words: &str,
) -> TestResult {
    let written = check_end("xterm", mode, end, exit, last_words)?;
    assert!(
        written.contains(PASTE_AS_ONE),
        "the lines were not edited: {written:?}"
    );
    Ok(())
}

#[test]
fn a_key_leaves_the_terminal_as_it_was() -> TestResult {
    let (ctrl_c, ctrl_d) = ("\x03", "\x04");
    for mode in [COMMANDS, APRS] {
        for key in [ctrl_c, ctrl_d, "quit\r"] {
            check_usual_end(
                mode,
                |terminal, _program| terminal.press(key),
                Exit::Success,
                "Goodbye.",
            )
            .map_err(|error| format!("{mode:?}, {key:?}: {error}"))?;
        }
    }
    Ok(())
}

#[test]
fn a_signal_leaves_the_terminal_as_it_was() -> TestResult {
    for mode in [COMMANDS, APRS] {
        for signal in [Signal::Terminate, Signal::Hangup] {
            check_usual_end(
                mode,
                |_terminal, program| program.send(signal),
                Exit::Signal(signal),
                &format!("Error: {signal} signal received"),
            )
            .map_err(|error| format!("{mode:?}, {signal}: {error}"))?;
        }
    }
    Ok(())
}

/// At the prompt, the terminal sends no signal for Ctrl-C, but `kill` can.
#[test]
fn an_interrupt_is_like_ctrl_c() -> TestResult {
    for mode in [COMMANDS, APRS] {
        check_usual_end(
            mode,
            |_terminal, program| program.send(Signal::Interrupt),
            Exit::Success,
            "Goodbye.",
        )
        .map_err(|error| format!("{mode:?}: {error}"))?;
    }
    Ok(())
}

/// The user has typed something. After Escape, which shows nothing, the editor
/// waits for one more key.
#[test]
fn a_signal_does_not_wait_for_the_rest_of_a_line() -> TestResult {
    for (keys, shown) in [("freq", "freq"), ("\x1b", "")] {
        check_usual_end(
            COMMANDS,
            |terminal, program| {
                terminal.press(keys)?;
                terminal.wait_for_text(shown)?;
                program.send(Signal::Terminate)
            },
            Exit::Signal(Signal::Terminate),
            "Error: termination signal received",
        )
        .map_err(|error| format!("{keys:?}: {error}"))?;
    }
    Ok(())
}

/// Emacs is one, for example. The terminal itself reads the lines, and sends a
/// signal for Ctrl-C.
#[test]
fn a_dumb_terminal_gets_only_text() -> TestResult {
    let terminate = Signal::Terminate;
    for mode in [COMMANDS, APRS] {
        for (signal, exit, last_words) in [
            (Signal::Interrupt, Exit::Success, "Goodbye."),
            (
                terminate,
                Exit::Signal(terminate),
                "Error: termination signal received",
            ),
        ] {
            let end = |_terminal: &mut PseudoTerminal, program: &Program| program.send(signal);
            let written = check_end("dumb", mode, end, exit, last_words)
                .map_err(|error| format!("{mode:?}, {signal}: {error}"))?;
            assert!(!written.contains('\x1b'), "control sequences: {written:?}");
        }
    }
    Ok(())
}

/// The window was closed. The terminal can be neither read nor written.
#[test]
fn the_program_does_not_outlive_its_terminal() -> TestResult {
    let mut terminal = PseudoTerminal::open()?;
    let mut program = wait_at_prompt(&mut terminal, "xterm", APRS)?;
    drop(terminal);
    program.send(Signal::Hangup)?;
    let status = program.wait_for_end()?;
    assert!(status.code().is_some(), "it ends by itself: {status}");
    Ok(())
}
