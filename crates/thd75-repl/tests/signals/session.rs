//! Runs of the program that get a signal while a command runs, or at a prompt.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::Command;
use std::thread;

use cli_console::Signal;
use cli_console::testing::{Program, wait_for};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// The event when a radio that does not answer any more gets a command.
const NO_ANSWER: &str = "mock: accepting unscripted write";

/// The program with a scripted radio. Its commands come through a pipe that
/// stays open, and all that it prints goes to its log.
struct Session {
    program: Program,
    input: File,
    directory: PathBuf,
    /// How much of the log [`Self::wait_for`] has gone through.
    seen: usize,
}

impl Session {
    /// Start the program with these arguments. `name` is that of the test.
    fn start(name: &str, arguments: &[&str]) -> io::Result<Self> {
        let directory =
            std::env::temp_dir().join(format!("thd75-repl-signals-{}-{name}", std::process::id()));
        std::fs::create_dir(&directory)?;
        let pipe = directory.join("input");
        let made = Command::new("mkfifo").arg(&pipe).status()?;
        if !made.success() {
            return Err(io::Error::other(format!("mkfifo: {made}")));
        }
        // Open for both directions, a pipe does not wait for its other end.
        let input = OpenOptions::new().read(true).write(true).open(&pipe)?;
        let program = Program::start(
            Command::new("sh")
                .args(["-c", r#"exec "$0" "$@" <"$INPUT" >&2"#])
                .args([env!("CARGO_BIN_EXE_thd75-repl"), "--yes"])
                .args(arguments)
                .current_dir(&directory)
                .env("INPUT", &pipe)
                .env("RUST_LOG", "debug"),
            directory.join("log"),
        )?;
        Ok(Self {
            program,
            input,
            directory,
            seen: 0,
        })
    }

    /// Enter a command, and wait until this text is printed after it.
    fn enter(&mut self, command: &str, text: &str) -> io::Result<()> {
        writeln!(self.input, "{command}")?;
        self.wait_for(text)
    }

    /// Wait until this text is printed after the one of the last call.
    fn wait_for(&mut self, text: &str) -> io::Result<()> {
        let mut log = String::new();
        let found = wait_for(text, || {
            log = self.program.log()?;
            let start = log.get(self.seen..).and_then(|new| new.find(text));
            Ok(start.map(|start| self.seen + start + text.len()))
        });
        self.seen = found.map_err(|error| io::Error::other(format!("{error}\n{log}")))?;
        Ok(())
    }

    /// Send a signal, and wait until the program ends. Return its exit code, and
    /// what it has printed after the text of the last [`Self::wait_for`].
    fn end(&mut self, signal: Signal) -> io::Result<(Option<i32>, String)> {
        self.program.send(signal)?;
        let status = self.program.wait_for_end();
        let log = self.program.log()?;
        let status = status.map_err(|error| io::Error::other(format!("{error}\n{log}")))?;
        Ok((status.code(), log.get(self.seen..).unwrap_or("").to_owned()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn ctrl_c_ends_a_command_also_after_a_monitor() -> TestResult {
    let mut session = Session::start("command", &["--mock-radio", "silent"])?;
    session.enter("monitor 1", "CAT monitor stopped.")?;
    session.enter("freq a", NO_ANSWER)?;
    let (code, end) = session.end(Signal::Interrupt)?;
    assert_eq!(code, Some(130), "{end}");
    assert!(!end.contains("Error: "), "it waited for the radio: {end}");
    Ok(())
}

#[test]
fn a_signal_does_not_leave_the_radio_in_programming_mode() -> TestResult {
    let mut session = Session::start("fm", &["--mock-radio", "fm"])?;
    session.enter("fm on", "programming mode entered")?;
    let (code, end) = session.end(Signal::Terminate)?;
    assert_eq!(code, Some(143), "{end}");
    for expected in [
        "programming mode exited",
        "\nError: termination signal received\n",
    ] {
        assert!(end.contains(expected), "missing {expected:?} in {end}");
    }
    Ok(())
}

#[test]
fn a_signal_at_the_prompt_of_aprs_mode_ends_the_mode() -> TestResult {
    for (signal, name, code) in [
        (Signal::Terminate, "termination", 143),
        (Signal::Interrupt, "interrupt", 130),
        (Signal::Hangup, "hangup", 129),
    ] {
        let mut session = Session::start(name, &["--mock-radio", "aprs"])?;
        session.enter("aprs start N0CALL a", "APRS mode is on.")?;
        let (exit, end) = session.end(signal)?;
        assert_eq!(exit, Some(code), "{name}: {end}");
        assert!(end.contains("ending KISS mode"), "{name}: {end}");
        // The radio took part, so there is no other error.
        let error = format!("\nError: {name} signal received\n");
        assert!(end.contains(&error), "missing {error:?} in {end}");
    }
    Ok(())
}

#[test]
fn ctrl_c_ends_only_the_monitor_and_sigterm_the_program() -> TestResult {
    let mut session = Session::start("monitor", &["--mock-radio", "aprs"])?;
    session.enter("aprs start N0CALL a", "APRS mode is on.")?;
    session.enter("monitor", "Monitoring APRS.")?;
    session.program.send(Signal::Interrupt)?;
    session.wait_for("Monitor stopped.")?;
    session.enter("stations", "No stations heard yet.")?;
    session.enter("monitor", "Monitoring APRS.")?;
    let (code, end) = session.end(Signal::Terminate)?;
    assert_eq!(code, Some(143), "{end}");
    assert!(end.contains("ending KISS mode"), "{end}");
    Ok(())
}

#[test]
fn a_signal_ends_a_monitor_when_the_setting_of_the_radio_is_back() -> TestResult {
    let start = |name| -> io::Result<Session> {
        let mut session = Session::start(name, &["--mock-radio", "silent"])?;
        session.enter("monitor", "setting auto-info mode enabled=true")?;
        Ok(session)
    };
    let back = "setting auto-info mode enabled=false";

    let mut session = start("watch")?;
    session.program.send(Signal::Interrupt)?;
    session.wait_for(back)?;
    session.wait_for("CAT monitor stopped.")?;
    session.enter("health", "CAT link: up")?;

    let (code, end) = start("watch-end")?.end(Signal::Terminate)?;
    assert_eq!(code, Some(143), "{end}");
    assert!(end.contains(back), "{end}");
    Ok(())
}

/// `tune` with `direct` needs a USB port, so its test is in the program.
#[test]
fn a_signal_waits_for_every_command_that_must_not_be_cut_off() -> TestResult {
    let cases: [(&str, &[&str], &str); 4] = [
        (
            "channel",
            &["--mock-radio", "silent"],
            "channel snapshot new.bin",
        ),
        (
            "profile",
            &["--mock-radio", "silent"],
            "profile save home beep",
        ),
        // A session would first send what ends KISS mode.
        (
            "dstar",
            &["--mock-radio", "dstar_silent", "dstar", "start", "N0CALL"],
            "",
        ),
        (
            "gateway",
            &["--mock-radio", "gateway_silent", "--set-gateway-off"],
            "",
        ),
    ];
    thread::scope(|scope| {
        // Each of them waits for seconds, so all run at the same time.
        let runs = cases.map(|(name, arguments, command)| {
            scope.spawn(move || is_not_cut_off(name, arguments, command))
        });
        for run in runs {
            run.join().map_err(|_panic| "a run panicked")??;
        }
        Ok(())
    })
}

/// Send SIGTERM while a command waits for a radio that does not answer any
/// more. It must still run into its time limit and tell about it.
fn is_not_cut_off(name: &str, arguments: &[&str], command: &str) -> TestResult {
    let mut session = Session::start(name, arguments)?;
    session.enter(command, NO_ANSWER)?;
    let (code, end) = session.end(Signal::Terminate)?;
    assert_eq!(code, Some(143), "{name}: {end}");
    let error = end
        .lines()
        .find(|line| line.starts_with("Error: "))
        .ok_or_else(|| format!("{name} was cut off: {end}"))?;
    assert_ne!(
        error, "Error: termination signal received",
        "{name} says nothing about the radio: {end}"
    );
    Ok(())
}
