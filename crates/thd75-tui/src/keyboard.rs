//! Waiting for a key, or for the end of the terminal.
//!
//! `crossterm` reads a terminal that was closed again and again, and never
//! returns. So [`Keyboard`] looks at the terminal before `crossterm` does.

use std::fs::File;
use std::io::{self, IsTerminal as _};
use std::os::fd::{AsFd as _, OwnedFd};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// The terminal from which `crossterm` reads.
#[derive(Debug)]
pub(crate) struct Keyboard(OwnedFd);

impl Keyboard {
    /// Find the terminal as `crossterm` does: it is stdin, or else that of the
    /// session.
    ///
    /// # Errors
    ///
    /// There is none.
    pub(crate) fn open() -> io::Result<Self> {
        let stdin = io::stdin();
        Ok(Self(if stdin.is_terminal() {
            stdin.as_fd().try_clone_to_owned()?
        } else {
            File::open("/dev/tty")?.into()
        }))
    }

    /// Wait for an event, at most for this time. `has_event` is
    /// [`crossterm::event::poll`].
    ///
    /// # Errors
    ///
    /// The terminal was closed, or cannot be read.
    pub(crate) fn poll(
        &self,
        timeout: Duration,
        mut has_event: impl FnMut(Duration) -> io::Result<bool>,
    ) -> io::Result<bool> {
        // One reading can give many events.
        let _more = self.has_input(Duration::ZERO)?;
        if has_event(Duration::ZERO)? {
            return Ok(true);
        }
        // `crossterm` leaves the rest of a long paste until the next key. Then
        // there is input at once, but no event, and `crossterm` has to wait.
        let has_input = self.has_input(timeout)?;
        has_event(if has_input { timeout } else { Duration::ZERO })
    }

    /// Wait for input, at most for this time. A signal ends the wait, too, for
    /// example that of a new window size.
    fn has_input(&self, timeout: Duration) -> io::Result<bool> {
        let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
        let mut terminal = [PollFd::new(&self.0, PollFlags::IN)];
        match poll(&mut terminal, Some(&timeout)) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let [terminal] = terminal;
        let found = terminal.revents();
        if found.contains(PollFlags::HUP) {
            let closed = "the terminal was closed";
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, closed));
        }
        Ok(!found.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use rustix::fs::{Mode, OFlags, open};
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Longer than a test takes.
    const LONG: Duration = Duration::from_secs(10);

    /// The window of a new terminal, and its keyboard.
    fn window() -> io::Result<(OwnedFd, Keyboard)> {
        let window = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        grantpt(&window)?;
        unlockpt(&window)?;
        let name = ptsname(&window, Vec::new())?;
        let terminal = open(&name, OFlags::RDWR | OFlags::NOCTTY, Mode::empty())?;
        Ok((window, Keyboard(terminal)))
    }

    #[test]
    fn a_closed_window_never_gets_to_crossterm() -> TestResult {
        let (window, keyboard) = window()?;
        assert!(
            !keyboard.poll(Duration::ZERO, |_timeout| Ok(false))?,
            "no key was pressed"
        );
        drop(window);
        let mut calls = 0;
        let closed = keyboard.poll(LONG, |_timeout| {
            calls += 1;
            Ok(true)
        });
        assert!(closed.is_err(), "{closed:?}");
        assert_eq!(calls, 0, "crossterm would read it for ever");
        Ok(())
    }

    #[test]
    fn a_rest_that_crossterm_leaves_does_not_keep_the_thread_busy() -> TestResult {
        let (window, keyboard) = window()?;
        let _written = rustix::io::write(&window, b"a long paste\n")?;
        let mut waits = Vec::new();
        let has_event = keyboard.poll(LONG, |timeout| {
            waits.push(timeout);
            Ok(false)
        })?;
        assert!(!has_event, "crossterm has none");
        assert_eq!(waits, [Duration::ZERO, LONG], "crossterm has to wait");
        Ok(())
    }
}
