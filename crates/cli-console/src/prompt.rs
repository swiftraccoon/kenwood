//! A prompt at which somebody edits lines.

use std::{fmt, io, thread};

#[cfg(unix)]
use rustix::termios::{
    LocalModes, OptionalActions, QueueSelector, Termios, tcflush, tcgetattr, tcsetattr,
};
use rustyline::error::ReadlineError;
use rustyline::{DefaultEditor, ExternalPrinter};
use tokio::sync::oneshot;

/// No line can be read.
#[derive(Debug, thiserror::Error)]
#[error("cannot read a line: {0}")]
pub struct PromptError(#[source] Cause);

#[derive(Debug, thiserror::Error)]
enum Cause {
    #[error(transparent)]
    Editor(#[from] ReadlineError),
    #[error(transparent)]
    Thread(#[from] io::Error),
    #[error("the editor stopped")]
    Stopped,
    #[error("the wait for the line before was cancelled")]
    Cancelled,
}

impl<E: Into<Cause>> From<E> for PromptError {
    fn from(cause: E) -> Self {
        Self(cause.into())
    }
}

/// An editor of lines, with a history.
///
/// Rustyline waits for the keys in a thread, and nothing can stop it. Meanwhile
/// the terminal has no echo. So a program that no longer wants the line, for
/// example after a signal, drops the future of [`Self::read_line`] and then the
/// `Prompt`. On Unix, that puts the terminal back and begins a new line. Print
/// only after it.
///
/// Lines that do not come from a terminal are read as they are.
///
/// ```no_run
/// use cli_console::aprintln;
/// use cli_console::prompt::Prompt;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut prompt = Prompt::new()?;
/// while let Some(line) = prompt.read_line("> ").await? {
///     aprintln!("{} characters", line.chars().count());
/// }
/// # Ok(())
/// # }
/// ```
pub struct Prompt {
    /// The thread has it while it waits for a line.
    editor: Option<Box<DefaultEditor>>,
    /// It prints nothing. Rustyline takes each SIGINT while it waits, and only
    /// with a printer does it wake up from one. `None` without a terminal.
    _printer: Option<Box<dyn ExternalPrinter + Send>>,
    /// `None` if stdin is no terminal.
    #[cfg(unix)]
    terminal: Option<Terminal>,
}

impl Prompt {
    /// Prepare the terminal, if there is one. Nothing is shown yet.
    ///
    /// # Errors
    ///
    /// Returns an error if the editor cannot use the terminal.
    pub fn new() -> Result<Self, PromptError> {
        let mut editor = Box::new(DefaultEditor::new()?);
        let printer = editor.create_external_printer().ok();
        Ok(Self {
            editor: Some(editor),
            _printer: printer
                .map(|printer| -> Box<dyn ExternalPrinter + Send> { Box::new(printer) }),
            #[cfg(unix)]
            terminal: Terminal::of_stdin(),
        })
    }

    /// Show `prompt` and wait for the next line, which goes into the history.
    ///
    /// `None` is the end of the input, or Ctrl-C at a terminal. Ctrl-C is a
    /// signal like the others instead if the lines do not come from a terminal,
    /// or from one that knows no control sequences (`TERM` is `dumb`).
    ///
    /// If this is cancelled, the thread still waits, and no other line can be
    /// read.
    ///
    /// # Errors
    ///
    /// Returns an error if the input cannot be read, or if an earlier call was
    /// cancelled.
    pub async fn read_line(&mut self, prompt: &str) -> Result<Option<String>, PromptError> {
        let mut editor = self.editor.take().ok_or(Cause::Cancelled)?;
        let prompt = prompt.to_owned();
        let (sender, receiver) = oneshot::channel();
        // The end of a Tokio runtime would wait for one of its own threads.
        let _thread = thread::Builder::new()
            .name("prompt".to_owned())
            .spawn(move || {
                let line = editor.readline(&prompt);
                if let Ok(line) = &line
                    && !line.trim().is_empty()
                {
                    drop(editor.add_history_entry(line.trim()));
                }
                // Nobody takes it after a cancellation.
                drop(sender.send((editor, line)));
            })?;
        let (editor, line) = receiver.await.map_err(|_closed| Cause::Stopped)?;
        self.editor = Some(editor);
        match line {
            Ok(line) => Ok(Some(line)),
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl fmt::Debug for Prompt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Prompt")
            .field("waits", &self.editor.is_none())
            .finish_non_exhaustive()
    }
}

#[cfg(unix)]
impl Drop for Prompt {
    /// Put the terminal back if the thread still waits. After a line, Rustyline
    /// has done that.
    fn drop(&mut self) {
        if self.editor.is_none()
            && let Some(terminal) = &self.terminal
        {
            terminal.put_back();
        }
    }
}

/// The terminal of stdin with its modes before the first prompt: echo, whole
/// lines and so on.
#[cfg(unix)]
struct Terminal(Termios);

#[cfg(unix)]
impl Terminal {
    fn of_stdin() -> Option<Self> {
        tcgetattr(io::stdin()).ok().map(Self)
    }

    /// Undo what Rustyline did for the prompt, and begin a line after it.
    fn put_back(&self) {
        /// Ends the mode for pasted text, which Rustyline begins.
        const PASTE_AS_TYPED: &[u8] = b"\x1b[?2004l";
        /// How long the thread may take until it waits.
        const PAUSE: std::time::Duration = std::time::Duration::from_millis(5);

        let terminal = io::stdin();
        // The thread may have begun just now, and then still takes away the echo.
        // With a `TERM` such as `dumb` it never does.
        for _ in 0..20 {
            match tcgetattr(&terminal) {
                Ok(modes) if modes.local_modes.contains(LocalModes::ICANON) => {
                    thread::sleep(PAUSE);
                }
                Ok(_single_keys) => {
                    // The thread would still show the keys that wait.
                    let _keys = tcflush(&terminal, QueueSelector::IFlush);
                    let _modes = tcsetattr(&terminal, OptionalActions::Now, &self.0);
                    let _paste = rustix::io::write(&terminal, PASTE_AS_TYPED);
                    break;
                }
                // The window was closed.
                Err(_gone) => return,
            }
        }
        let _line = rustix::io::write(&terminal, b"\n");
    }
}
