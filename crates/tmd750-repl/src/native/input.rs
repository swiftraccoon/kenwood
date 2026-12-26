//! Command lines from stdin that Ctrl-C can end at any time.
//!
//! | Stdin | How it is read |
//! | --- | --- |
//! | a terminal, with stdout on one too, and `TERM` not `dumb`, `cons25` or `emacs` | Rustyline, with editing and history |
//! | another terminal, or a pipe (Unix) | nonblocking, without editing |
//! | a file (Unix) | whole, up to 1 MiB, before the radio is opened |
//!
//! A line has at most 4096 bytes. Input from a pipe or a file is a script.
//!
//! Rustyline blocks, so it runs on a thread that is always joined. To end it,
//! that thread gets a SIGINT. Rustyline installs and removes a SIGINT handler
//! of its own for the whole process; a Tokio handler is registered for as long
//! as it is in use, so that no signal ends the process in between. The flags of
//! a descriptor that was made nonblocking are restored at the end.

use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::aeprintln;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;

use crate::{AppResult, PROMPT};

#[cfg(unix)]
use std::collections::VecDeque;
#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::thread::JoinHandleExt;
#[cfg(unix)]
use std::thread::JoinHandle;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
#[cfg(unix)]
use tokio::io::Interest;
#[cfg(unix)]
use tokio::io::unix::AsyncFd;

#[cfg(test)]
mod tests;

/// Longest line, without its newline but with a CR before it.
const MAX_LINE_BYTES: usize = 4096;
/// Longest script file.
#[cfg(unix)]
const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
#[cfg(unix)]
const READ_BYTES: usize = 1024;
#[cfg(unix)]
const CANCELLATION_POLL: Duration = Duration::from_millis(10);

/// A complete command or an orderly end of input.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    Line(String),
    Eof,
    Interrupted,
}

/// What a line does that is no command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputMode {
    /// It is reported, and the session goes on: stdin is a terminal.
    Interactive,
    /// It ends the session: stdin is a script.
    Batch,
}

impl InputMode {
    const fn from_terminal(is_terminal: bool) -> Self {
        if is_terminal {
            Self::Interactive
        } else {
            Self::Batch
        }
    }
}

/// A source of command lines.
pub(super) trait CommandInput {
    /// The mode, which stays the same after `close`.
    fn mode(&self) -> InputMode;

    /// Wait for one line. No thread is left behind.
    async fn next(&mut self, cancelled: &AtomicBool) -> AppResult<Event>;

    /// End the input. Fails when the flags of the descriptor cannot be restored.
    fn close(&mut self) -> AppResult<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct SystemInput {
    source: Option<Source>,
    mode: InputMode,
}

#[derive(Debug)]
enum Source {
    Terminal(Box<TerminalInput>),
    #[cfg(unix)]
    Ready(Box<ReadyInput>),
    #[cfg(unix)]
    Script(ScriptInput),
}

impl SystemInput {
    /// Prepare to read this stdin.
    ///
    /// Must run inside a Tokio runtime with I/O, and before the radio is opened,
    /// because it can wait for a script file.
    pub(super) fn new() -> AppResult<Self> {
        let stdin = io::stdin();
        let mode = InputMode::from_terminal(stdin.is_terminal());
        let term = std::env::var("TERM").ok();
        let source = if rich_terminal(
            stdin.is_terminal(),
            io::stdout().is_terminal(),
            term.as_deref(),
        ) {
            Source::Terminal(Box::new(TerminalInput::new()?))
        } else {
            #[cfg(unix)]
            {
                let file = File::from(stdin.as_fd().try_clone_to_owned()?);
                if file.metadata()?.is_file() {
                    Source::Script(ScriptInput::load(file)?)
                } else {
                    Source::Ready(Box::new(ReadyInput::new(file)?))
                }
            }
            #[cfg(not(unix))]
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "cancellable native Bluetooth command input requires Unix or a supported terminal",
                )
                .into());
            }
        };
        Ok(Self {
            source: Some(source),
            mode,
        })
    }
}

impl CommandInput for SystemInput {
    fn mode(&self) -> InputMode {
        self.mode
    }

    async fn next(&mut self, cancelled: &AtomicBool) -> AppResult<Event> {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(Event::Interrupted);
        }
        match self.source.as_mut().ok_or_else(input_closed)? {
            Source::Terminal(input) => input.next(cancelled).await,
            #[cfg(unix)]
            Source::Ready(input) => input.next(cancelled).await.map_err(Into::into),
            #[cfg(unix)]
            Source::Script(input) => input.next().map_err(Into::into),
        }
    }

    fn close(&mut self) -> AppResult<()> {
        let Some(source) = self.source.take() else {
            return Ok(());
        };
        #[cfg(unix)]
        if let Source::Ready(mut input) = source {
            input.close()?;
        }
        #[cfg(not(unix))]
        drop(source);
        Ok(())
    }
}

fn rich_terminal(input_is_terminal: bool, output_is_terminal: bool, term: Option<&str>) -> bool {
    // Rustyline installs its Unix interrupt wake pipe only for a TTY output.
    input_is_terminal
        && output_is_terminal
        && term.is_none_or(|term| {
            !["dumb", "cons25", "emacs"]
                .iter()
                .any(|unsupported| term.eq_ignore_ascii_case(unsupported))
        })
}

fn input_closed() -> io::Error {
    io::Error::other("command input is already closed")
}

fn line_too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("command input exceeds {MAX_LINE_BYTES} bytes before the newline"),
    )
}

#[derive(Debug)]
struct TerminalInput {
    editor: Option<DefaultEditor>,
    #[cfg(unix)]
    _interrupts: tokio::signal::unix::Signal,
}

impl TerminalInput {
    fn new() -> AppResult<Self> {
        Ok(Self {
            editor: Some(DefaultEditor::new()?),
            #[cfg(unix)]
            _interrupts: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?,
        })
    }

    async fn next(&mut self, cancelled: &AtomicBool) -> AppResult<Event> {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(Event::Interrupted);
        }
        let editor = self.editor.take().ok_or_else(input_closed)?;
        #[cfg(unix)]
        let worker = std::thread::Builder::new()
            .name("tmd750-input".to_owned())
            .spawn(move || read_terminal(editor))?;
        #[cfg(unix)]
        let ((editor, result), wake_error) =
            join_terminal(worker, cancelled, interrupt_terminal).await?;
        #[cfg(not(unix))]
        let (editor, result) = tokio::task::spawn_blocking(move || read_terminal(editor)).await?;
        self.editor = Some(editor);
        #[cfg(unix)]
        if let Some(source) = wake_error {
            return Err(TerminalWakeFailure {
                source,
                reader_error: result.err(),
            }
            .into());
        }
        let event = terminal_event(result)?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(Event::Interrupted);
        }
        if let Event::Line(line) = &event
            && !line.trim().is_empty()
            && let Some(editor) = &mut self.editor
            && let Err(error) = editor.add_history_entry(line)
        {
            aeprintln!("Warning: history entry was not recorded: {error}");
        }
        Ok(event)
    }
}

fn read_terminal(mut editor: DefaultEditor) -> (DefaultEditor, Result<String, ReadlineError>) {
    let result = editor.readline(PROMPT);
    (editor, result)
}

/// Send SIGINT to the thread that reads, to wake it.
///
/// The ID of a thread is [valid until it is joined][posix], and nothing joins
/// it during this borrow.
///
/// [posix]: https://pubs.opengroup.org/onlinepubs/9799919799/functions/V2_chap02.html#tag_16_09_02
#[cfg(unix)]
fn interrupt_terminal<T>(worker: &JoinHandle<T>) -> io::Result<()> {
    // Nix 0.31 looks for -1 and errno, but pthread_kill returns its error as a
    // positive number: `Ok(())` does not say that the signal arrived.
    nix::sys::pthread::pthread_kill(worker.as_pthread_t(), nix::sys::signal::Signal::SIGINT)
        .map_err(Into::into)
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
#[error("terminal reader worker failed: {source}; cancellation wake failure: {wake_error:?}")]
struct TerminalJoinFailure {
    source: io::Error,
    wake_error: Option<io::Error>,
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
#[error("waking terminal input failed: {source}; reader failure: {reader_error:?}")]
struct TerminalWakeFailure {
    source: io::Error,
    reader_error: Option<ReadlineError>,
}

/// Wait for the thread that reads and return its value, with the first error of
/// waking it. After a cancellation it is woken until it ends.
#[cfg(unix)]
async fn join_terminal<T>(
    worker: JoinHandle<T>,
    cancelled: &AtomicBool,
    mut interrupt: impl FnMut(&JoinHandle<T>) -> io::Result<()>,
) -> Result<(T, Option<io::Error>), TerminalJoinFailure> {
    let mut wake_error = None;
    loop {
        if worker.is_finished() {
            return match worker.join() {
                Ok(value) => Ok((value, wake_error)),
                Err(panic) => Err(TerminalJoinFailure {
                    source: terminal_panic(panic.as_ref()),
                    wake_error,
                }),
            };
        }
        if cancelled.load(Ordering::Relaxed)
            && let Err(error) = interrupt(&worker)
            && wake_error.is_none()
        {
            wake_error = Some(error);
        }
        tokio::time::sleep(CANCELLATION_POLL).await;
    }
}

#[cfg(unix)]
fn terminal_panic(panic: &(dyn std::any::Any + Send)) -> io::Error {
    let message = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    io::Error::other(format!("terminal reader panicked: {message}"))
}

fn terminal_event(result: Result<String, ReadlineError>) -> AppResult<Event> {
    match result {
        Ok(line) if line.len() > MAX_LINE_BYTES => Err(line_too_long().into()),
        Ok(line) => Ok(Event::Line(line)),
        Err(ReadlineError::Eof) => Ok(Event::Eof),
        Err(ReadlineError::Interrupted) => Ok(Event::Interrupted),
        #[cfg(unix)]
        Err(ReadlineError::Signal(rustyline::error::Signal::Interrupt)) => Ok(Event::Interrupted),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
#[derive(Debug, Default)]
struct LineBuffer {
    pending: VecDeque<u8>,
    partial: Vec<u8>,
    eof: bool,
}

#[cfg(unix)]
impl LineBuffer {
    fn next(&mut self) -> io::Result<Option<Event>> {
        while let Some(byte) = self.pending.pop_front() {
            if byte == b'\n' {
                if self.partial.last() == Some(&b'\r') {
                    let _cr = self.partial.pop();
                }
                return self.line().map(Some);
            }
            if self.partial.len() == MAX_LINE_BYTES {
                return Err(line_too_long());
            }
            self.partial.push(byte);
        }
        if self.eof {
            if self.partial.is_empty() {
                Ok(Some(Event::Eof))
            } else {
                self.line().map(Some)
            }
        } else {
            Ok(None)
        }
    }

    fn line(&mut self) -> io::Result<Event> {
        let bytes = std::mem::take(&mut self.partial);
        String::from_utf8(bytes)
            .map(Event::Line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn receive(&mut self, bytes: &[u8]) {
        self.eof = bytes.is_empty();
        self.pending.extend(bytes.iter().copied());
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct ScriptInput {
    bytes: io::Cursor<Vec<u8>>,
    lines: LineBuffer,
}

#[cfg(unix)]
impl ScriptInput {
    fn load(file: File) -> io::Result<Self> {
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_SCRIPT_BYTES + 1)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let _read = file.take(limit).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_SCRIPT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("command script exceeds {MAX_SCRIPT_BYTES} bytes"),
            ));
        }
        Ok(Self {
            bytes: io::Cursor::new(bytes),
            lines: LineBuffer::default(),
        })
    }

    fn next(&mut self) -> io::Result<Event> {
        loop {
            if let Some(event) = self.lines.next()? {
                return Ok(event);
            }
            let mut bytes = [0; READ_BYTES];
            let count = self.bytes.read(&mut bytes)?;
            self.lines.receive(bytes.get(..count).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid script read length")
            })?);
        }
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct FlaggedFile {
    file: File,
    original_flags: OFlags,
    restored: bool,
}

#[cfg(unix)]
impl FlaggedFile {
    fn new(file: File) -> io::Result<Self> {
        let original_flags = fcntl_getfl(&file)?;
        fcntl_setfl(&file, original_flags | OFlags::NONBLOCK)?;
        Ok(Self {
            file,
            original_flags,
            restored: false,
        })
    }

    fn restore(&mut self) -> io::Result<()> {
        self.restore_with(|file, flags| fcntl_setfl(file, flags).map_err(Into::into))
    }

    fn restore_with(
        &mut self,
        restore: impl FnOnce(&File, OFlags) -> io::Result<()>,
    ) -> io::Result<()> {
        if !self.restored {
            restore(&self.file, self.original_flags)?;
            self.restored = true;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl AsRawFd for FlaggedFile {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

#[cfg(unix)]
impl Drop for FlaggedFile {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            aeprintln!("Restoring command-input flags failed: {error}");
        }
    }
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
#[error(
    "command input registration failed: {source}; restoring its flags also failed: {restoration}"
)]
struct RegistrationFailure {
    source: io::Error,
    restoration: io::Error,
}

#[cfg(unix)]
#[derive(Debug)]
struct ReadyInput {
    descriptor: Option<AsyncFd<FlaggedFile>>,
    lines: LineBuffer,
    terminal: bool,
}

#[cfg(unix)]
impl ReadyInput {
    fn new(file: File) -> AppResult<Self> {
        // Fail on a missing runtime before the descriptor flags are changed.
        let _runtime = tokio::runtime::Handle::try_current()?;
        let terminal = file.is_terminal();
        let file = FlaggedFile::new(file)?;
        #[expect(
            deprecated,
            reason = "tokio registers an AsyncFd otherwise only through the unsafe \
                      register_with_interest, and this crate forbids unsafe code; FlaggedFile \
                      owns its File for the AsyncFd's whole lifetime, so the descriptor stays \
                      open and unchanged, which is that function's safety contract"
        )]
        let descriptor = match AsyncFd::try_with_interest(file, Interest::READABLE) {
            Ok(descriptor) => descriptor,
            Err(error) => {
                let (mut file, source) = error.into_parts();
                return match file.restore() {
                    Ok(()) => Err(source.into()),
                    Err(restoration) => Err(RegistrationFailure {
                        source,
                        restoration,
                    }
                    .into()),
                };
            }
        };
        Ok(Self {
            descriptor: Some(descriptor),
            lines: LineBuffer::default(),
            terminal,
        })
    }

    async fn next(&mut self, cancelled: &AtomicBool) -> io::Result<Event> {
        if self.terminal && !cancelled.load(Ordering::Relaxed) {
            let mut output = io::stdout().lock();
            output.write_all(PROMPT.as_bytes())?;
            output.flush()?;
        }
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(Event::Interrupted);
            }
            if let Some(event) = self.lines.next()? {
                return Ok(event);
            }
            let descriptor = self.descriptor.as_ref().ok_or_else(input_closed)?;
            let mut ready = tokio::select! {
                biased;
                () = cancelled_input(cancelled) => return Ok(Event::Interrupted),
                ready = descriptor.readable() => ready?,
            };
            let mut bytes = [0; READ_BYTES];
            match ready.try_io(|descriptor| {
                let mut reader = &descriptor.get_ref().file;
                reader.read(&mut bytes)
            }) {
                Ok(Ok(count)) => self.lines.receive(bytes.get(..count).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid command-input read length",
                    )
                })?),
                Ok(Err(error)) if error.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(error)) => return Err(error),
                Err(_not_ready) => {}
            }
        }
    }

    fn close(&mut self) -> io::Result<()> {
        if let Some(descriptor) = self.descriptor.take() {
            descriptor.into_inner().restore()?;
        }
        Ok(())
    }
}

#[cfg(unix)]
async fn cancelled_input(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCELLATION_POLL).await;
    }
}
