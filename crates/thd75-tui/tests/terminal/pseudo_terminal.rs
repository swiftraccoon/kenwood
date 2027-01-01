//! A terminal that only the test sees, and a program in it.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::process::{Child, Command, ExitStatus};

use cli_console::Signal;
use cli_console::testing::wait_for;
use rustix::fs::{Mode, OFlags, fcntl_setfl, open};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::process::{self, Pid, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};

/// Printed by [`PseudoTerminal::prompt`], as a shell does after a program.
pub(crate) const PROMPT: &str = "$ ";

/// A terminal with 80 columns and 24 lines.
pub(crate) struct PseudoTerminal {
    /// Takes the keys and has what a window would show.
    window: File,
    /// What a program gets as its input and output. The test keeps it open, so that
    /// the modes and the last lines outlive the program.
    device: File,
    written: Vec<u8>,
}

impl PseudoTerminal {
    pub(crate) fn open() -> io::Result<Self> {
        let window = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        // A program that had this end, too, would keep a closed window open.
        fcntl_setfd(&window, FdFlags::CLOEXEC)?;
        grantpt(&window)?;
        unlockpt(&window)?;
        let name = ptsname(&window, Vec::new())?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let device = open(&name, flags, Mode::empty())?;
        fcntl_setfl(&window, OFlags::NONBLOCK)?;
        let size = Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&device, size)?;
        Ok(Self {
            window: window.into(),
            device: device.into(),
            written: Vec::new(),
        })
    }

    /// Start a program in this terminal.
    pub(crate) fn start(&self, command: &mut Command) -> io::Result<Program> {
        let child = command
            .stdin(self.device.try_clone()?)
            .stdout(self.device.try_clone()?)
            .stderr(self.device.try_clone()?)
            .spawn()?;
        Ok(Program(child))
    }

    /// What the terminal does by itself with keys and text: echo, whole lines,
    /// Ctrl-C, ends of lines and so on.
    pub(crate) fn modes(&self) -> io::Result<String> {
        let mut modes = tcgetattr(&self.device)?;
        // macOS adds this by itself when a program returns to whole lines, and takes
        // it away when the next one is read.
        modes.local_modes.remove(LocalModes::PENDIN);
        Ok(format!("{modes:?}"))
    }

    pub(crate) fn press(&mut self, keys: &str) -> io::Result<()> {
        self.window.write_all(keys.as_bytes())
    }

    /// Everything that was written until now, with the control sequences.
    fn written(&mut self) -> io::Result<String> {
        match self.window.read_to_end(&mut self.written) {
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
            _ => {}
        }
        Ok(String::from_utf8_lossy(&self.written).into_owned())
    }

    /// Wait until the program has written this.
    pub(crate) fn wait_for_text(&mut self, text: &str) -> io::Result<()> {
        wait_for(text, || Ok(self.written()?.contains(text).then_some(())))
    }

    /// Wait until the program ends by itself.
    pub(crate) fn wait_for_end(&mut self, program: &mut Program) -> io::Result<ExitStatus> {
        wait_for("the end of the program", || {
            // A program cannot write to a terminal that nobody reads.
            let _written = self.written()?;
            program.0.try_wait()
        })
    }

    /// Print [`PROMPT`], and return everything that was written up to it.
    pub(crate) fn prompt(&mut self) -> io::Result<String> {
        self.device.write_all(PROMPT.as_bytes())?;
        wait_for("the prompt", || {
            let written = self.written()?;
            Ok(written.ends_with(PROMPT).then_some(written))
        })
    }
}

/// A program that runs. Dropping it kills the program.
pub(crate) struct Program(Child);

impl Program {
    pub(crate) fn send(&self, signal: Signal) -> io::Result<()> {
        let signal = process::Signal::from_named_raw(signal.number().into())
            .ok_or_else(|| io::Error::other(format!("no signal {signal}")))?;
        Ok(kill_process(Pid::from_child(&self.0), signal)?)
    }

    /// Wait until the program ends by itself, without its terminal.
    pub(crate) fn wait_for_end(&mut self) -> io::Result<ExitStatus> {
        wait_for("the end of the program", || self.0.try_wait())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // Neither does anything after the end.
        let _killed = self.0.kill();
        let _ended = self.0.wait();
    }
}
