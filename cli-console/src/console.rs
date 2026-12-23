//! Messages on the output streams of the process.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::{Layout, Timestamp, UtcOffset};

static CONSOLE: Console = Console::new();

/// Output stream of a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    /// Standard output, which carries what the program was asked for.
    Stdout,
    /// Standard error, which carries errors and remarks.
    Stderr,
}

impl fmt::Display for Stream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        })
    }
}

/// First failed write or flush of an output stream.
///
/// The [`io::Error`] is the [source](Error::source) of this error.
#[derive(Clone, Debug)]
pub struct OutputError {
    stream: Stream,
    source: Arc<io::Error>,
}

impl OutputError {
    pub(crate) fn new(stream: Stream, source: io::Error) -> Self {
        Self {
            stream,
            source: Arc::new(source),
        }
    }

    /// Stream that failed.
    #[must_use]
    pub const fn stream(&self) -> Stream {
        self.stream
    }
}

impl fmt::Display for OutputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} output failed: {}", self.stream, self.source)
    }
}

impl Error for OutputError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// How the messages of a process are printed.
///
/// The default prints unwrapped lines without a time and retains none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Shape of the lines on both streams.
    pub layout: Layout,
    /// Offset of the clock that precedes every line, or `None` for no clock.
    pub timestamps: Option<UtcOffset>,
    /// Number of the latest lines on stdout that [`replay`] can print again.
    pub history: usize,
}

/// Lines and failure of one stream.
#[derive(Debug)]
struct Output {
    failure: Option<OutputError>,
    capacity: usize,
    history: VecDeque<String>,
}

impl Output {
    const fn new() -> Self {
        Self {
            failure: None,
            capacity: 0,
            history: VecDeque::new(),
        }
    }

    fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        while self.history.len() > capacity {
            drop(self.history.pop_front());
        }
    }

    fn record(&mut self, line: String) {
        if self.capacity == 0 {
            return;
        }
        while self.history.len() >= self.capacity {
            drop(self.history.pop_front());
        }
        self.history.push_back(line);
    }

    /// Write lines unless the stream has failed, and keep its first failure.
    fn print(&mut self, stream: Stream, writer: &mut impl Write, lines: Vec<String>) {
        if self.failure.is_some() {
            return;
        }
        for mut line in lines {
            line.push('\n');
            if let Err(source) = writer.write_all(line.as_bytes()) {
                self.failure = Some(OutputError::new(stream, source));
                return;
            }
            line.truncate(line.len() - 1);
            self.record(line);
        }
        if let Err(source) = writer.flush() {
            self.failure = Some(OutputError::new(stream, source));
        }
    }

    /// Write the latest lines again without recording them.
    fn replay(&mut self, stream: Stream, writer: &mut impl Write, count: usize) -> usize {
        let skipped = self.history.len().saturating_sub(count);
        let mut text = String::new();
        for line in self.history.iter().skip(skipped) {
            text.push_str(line);
            text.push('\n');
        }
        if self.failure.is_none()
            && let Err(source) = writer
                .write_all(text.as_bytes())
                .and_then(|()| writer.flush())
        {
            self.failure = Some(OutputError::new(stream, source));
        }
        self.history.len() - skipped
    }
}

/// Settings and streams of a process.
///
/// Locks are taken in the order standard stream, [`Output`], [`Settings`]. A
/// thread may hold the lock of a standard stream for other output and still
/// print a message, while another thread waits to print one.
struct Console {
    settings: Mutex<Settings>,
    stdout: Mutex<Output>,
    stderr: Mutex<Output>,
}

impl Console {
    const fn new() -> Self {
        Self {
            settings: Mutex::new(Settings {
                layout: Layout::Unwrapped,
                timestamps: None,
                history: 0,
            }),
            stdout: Mutex::new(Output::new()),
            stderr: Mutex::new(Output::new()),
        }
    }

    fn configure(&self, settings: Settings) {
        *lock(&self.settings) = settings;
        lock(&self.stdout).set_capacity(settings.history);
    }

    const fn output(&self, stream: Stream) -> &Mutex<Output> {
        match stream {
            Stream::Stdout => &self.stdout,
            Stream::Stderr => &self.stderr,
        }
    }

    fn print(&self, stream: Stream, writer: &mut impl Write, message: &str) {
        let mut output = lock(self.output(stream));
        let settings = *lock(&self.settings);
        let time = settings.timestamps.map(Timestamp::now);
        output.print(stream, writer, settings.layout.render(message, time));
    }

    fn check(&self) -> Result<(), OutputError> {
        [Stream::Stdout, Stream::Stderr]
            .into_iter()
            .find_map(|stream| lock(self.output(stream)).failure.clone())
            .map_or(Ok(()), Err)
    }
}

/// Lock a value that stays usable when another thread panicked with the lock.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Select how this process prints its messages from now on.
///
/// Lines that were printed before stay as they are. A smaller history forgets
/// its oldest lines at once.
pub fn configure(settings: Settings) {
    CONSOLE.configure(settings);
}

/// Print one message on a stream of this process.
///
/// This is the function behind [`aprintln!`](crate::aprintln) and
/// [`aeprintln!`](crate::aeprintln).
///
/// Messages of several threads do not mix on a stream. A line on stdout enters
/// the history once it has been written completely. After the first failed
/// write or flush, a stream prints nothing more and [`check`] returns the
/// failure; the other stream goes on. The call returns when the stream has
/// taken the message, and has no deadline of its own.
pub fn emit(stream: Stream, message: fmt::Arguments<'_>) {
    // Formatting may run code that prints, so it comes before the locks.
    let message = message.to_string();
    match stream {
        Stream::Stdout => CONSOLE.print(stream, &mut io::stdout().lock(), &message),
        Stream::Stderr => CONSOLE.print(stream, &mut io::stderr().lock(), &message),
    }
}

/// Print the latest `count` lines of stdout again, the oldest one first.
///
/// Returns how many lines the history held for this, at most `count`. The lines
/// look as they did the first time, with their original clock, and do not enter
/// the history again. [`Settings::history`] limits the history.
///
/// ```
/// use cli_console::{Settings, aprintln, configure, replay};
/// configure(Settings { history: 2, ..Settings::default() });
/// for band in ["A", "B", "C"] {
///     aprintln!("Band: {band}");
/// }
/// assert_eq!(replay(usize::MAX), 2);
/// ```
#[must_use = "zero means that nothing was printed"]
pub fn replay(count: usize) -> usize {
    let mut stdout = io::stdout().lock();
    lock(&CONSOLE.stdout).replay(Stream::Stdout, &mut stdout, count)
}

/// Whether all messages so far have been written.
///
/// A program that must stop when nobody reads its output calls this between its
/// steps, and completes a started exchange with a device first.
/// [`finish`](crate::finish) calls it at the end.
///
/// # Errors
///
/// Returns the first failure of stdout, or else the first failure of stderr. A
/// closed pipe is such a failure. It stays for the rest of the process.
pub fn check() -> Result<(), OutputError> {
    CONSOLE.check()
}

/// Print a message on stdout.
///
/// Takes the arguments of [`format!`] and prints through [`emit`], so the
/// [`Settings`] of the process apply. Unlike [`println!`], it does not panic
/// when stdout is closed.
///
/// ```
/// cli_console::aprintln!("Status: {}", "ready");
/// ```
#[macro_export]
macro_rules! aprintln {
    () => {
        $crate::emit($crate::Stream::Stdout, ::std::format_args!(""))
    };
    ($($argument:tt)+) => {
        $crate::emit($crate::Stream::Stdout, ::std::format_args!($($argument)+))
    };
}

/// Print a message on stderr.
///
/// Takes the arguments of [`format!`] and prints through [`emit`], so the
/// [`Settings`] of the process apply. Unlike [`eprintln!`], it does not panic
/// when stderr is closed.
///
/// ```
/// cli_console::aeprintln!("Warning: {}", "no log directory is known");
/// ```
#[macro_export]
macro_rules! aeprintln {
    () => {
        $crate::emit($crate::Stream::Stderr, ::std::format_args!(""))
    };
    ($($argument:tt)+) => {
        $crate::emit($crate::Stream::Stderr, ::std::format_args!($($argument)+))
    };
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    /// Accepts a number of writes, then fails; or fails on every flush.
    #[derive(Debug)]
    struct FailingWriter {
        written: Vec<u8>,
        writes: usize,
        flush_fails: bool,
    }

    impl FailingWriter {
        const fn after_writes(writes: usize) -> Self {
            Self {
                written: Vec::new(),
                writes,
                flush_fails: false,
            }
        }

        const fn on_flush() -> Self {
            Self {
                written: Vec::new(),
                writes: usize::MAX,
                flush_fails: true,
            }
        }
    }

    impl Write for FailingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let Some(writes) = self.writes.checked_sub(1) else {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed sink"));
            };
            self.writes = writes;
            self.written.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.flush_fails {
                Err(io::Error::other("flush failed"))
            } else {
                Ok(())
            }
        }
    }

    fn with_history(lines: usize) -> Console {
        let console = Console::new();
        console.configure(Settings {
            history: lines,
            ..Settings::default()
        });
        console
    }

    fn history(console: &Console) -> Vec<String> {
        lock(&console.stdout).history.iter().cloned().collect()
    }

    #[test]
    fn history_resize_and_record_share_one_bounded_state() {
        let console = with_history(3);
        let mut sink = Vec::new();
        console.print(Stream::Stdout, &mut sink, "alpha\nbravo\ncharlie\ndelta");
        assert_eq!(
            sink, b"alpha\nbravo\ncharlie\ndelta\n",
            "the history does not limit the output"
        );
        assert_eq!(
            history(&console),
            ["bravo", "charlie", "delta"],
            "the oldest line is forgotten"
        );
        console.configure(Settings {
            history: 1,
            ..Settings::default()
        });
        assert_eq!(history(&console), ["delta"], "less room keeps the latest");
        console.configure(Settings::default());
        console.print(Stream::Stdout, &mut sink, "ignored");
        assert!(
            history(&console).is_empty(),
            "zero capacity clears and disables storage"
        );
    }

    #[test]
    fn only_stdout_enters_the_history() {
        let console = with_history(5);
        let mut sink = Vec::new();
        console.print(Stream::Stderr, &mut sink, "Warning: low voltage");
        assert_eq!(sink, b"Warning: low voltage\n", "the line is printed");
        assert!(history(&console).is_empty(), "stderr has no history");
    }

    #[test]
    fn history_records_only_complete_written_lines() -> TestResult {
        let console = with_history(5);
        let mut broken = FailingWriter::after_writes(1);
        console.print(Stream::Stdout, &mut broken, "first\nsecond");
        assert_eq!(broken.written, b"first\n", "the second write fails");
        assert_eq!(history(&console), ["first"], "\"second\" was not written");
        let failure = console.check().err().ok_or("write failure was discarded")?;
        assert_eq!(failure.stream(), Stream::Stdout, "{failure}");
        assert_eq!(
            failure.source.kind(),
            io::ErrorKind::BrokenPipe,
            "the answer of the system is kept"
        );
        Ok(())
    }

    #[test]
    fn a_failed_flush_is_reported_after_a_complete_write() -> TestResult {
        let console = with_history(5);
        let mut broken = FailingWriter::on_flush();
        console.print(Stream::Stdout, &mut broken, "ok");
        assert_eq!(broken.written, b"ok\n", "the write itself succeeds");
        assert_eq!(history(&console), ["ok"], "a written line is recorded");
        let failure = console.check().err().ok_or("flush failure was discarded")?;
        assert_eq!(
            failure.to_string(),
            "stdout output failed: flush failed",
            "the message names the stream and the cause"
        );
        let source = failure.source().ok_or("the cause was lost")?;
        assert!(source.is::<io::Error>(), "{source:?}");
        Ok(())
    }

    #[test]
    fn a_failed_stream_stays_silent_and_keeps_its_first_failure() -> TestResult {
        let console = with_history(5);
        console.print(Stream::Stdout, &mut FailingWriter::on_flush(), "first");
        let first = console.check().err().ok_or("missing output error")?;
        let mut later = FailingWriter::after_writes(0);
        console.print(Stream::Stdout, &mut later, "second");
        assert_eq!(
            lock(&console.stdout).replay(Stream::Stdout, &mut later, 5),
            1,
            "the history is still there"
        );
        assert_eq!(history(&console), ["first"], "nothing more was printed");
        let retained = console.check().err().ok_or("the failure was cleared")?;
        assert!(
            Arc::ptr_eq(&first.source, &retained.source),
            "a later write must not replace the failure: {retained}"
        );
        Ok(())
    }

    #[test]
    fn one_failed_stream_does_not_stop_the_other() -> TestResult {
        let console = Console::new();
        console.print(
            Stream::Stdout,
            &mut FailingWriter::after_writes(0),
            "status",
        );
        let mut stderr = Vec::new();
        console.print(Stream::Stderr, &mut stderr, "output failed");
        assert_eq!(stderr, b"output failed\n", "stderr still prints");
        console.print(Stream::Stderr, &mut FailingWriter::after_writes(0), "more");
        let failure = console.check().err().ok_or("missing output error")?;
        assert_eq!(failure.stream(), Stream::Stdout, "stdout is reported first");
        let failure = lock(&console.stderr)
            .failure
            .clone()
            .ok_or("the failure of stderr was not kept")?;
        assert_eq!(
            failure.to_string(),
            "stderr output failed: closed sink",
            "each stream keeps its own failure"
        );
        Ok(())
    }

    #[test]
    fn a_failure_of_stderr_alone_is_reported() -> TestResult {
        let console = Console::new();
        console.print(Stream::Stderr, &mut FailingWriter::after_writes(0), "note");
        let failure = console.check().err().ok_or("missing output error")?;
        assert_eq!(failure.stream(), Stream::Stderr, "{failure}");
        Ok(())
    }

    #[test]
    fn replay_repeats_the_latest_lines_as_they_were() {
        let console = with_history(3);
        console.configure(Settings {
            layout: Layout::Ascii,
            timestamps: Some(UtcOffset::UTC),
            history: 3,
        });
        let mut original = Vec::new();
        console.print(Stream::Stdout, &mut original, "Status: ready\nBand: A");
        // The clock of the replayed lines is the original one.
        console.configure(Settings {
            history: 3,
            ..Settings::default()
        });
        let mut stdout = lock(&console.stdout);
        let mut replayed = Vec::new();
        let count = stdout.replay(Stream::Stdout, &mut replayed, usize::MAX);
        assert_eq!(count, 2, "the history has two lines");
        assert_eq!(replayed, original, "the same bytes are printed again");
        assert_eq!(stdout.history.len(), 2, "a replay is not recorded");
        replayed.clear();
        let count = stdout.replay(Stream::Stdout, &mut replayed, 1);
        assert_eq!(count, 1, "one line was asked for");
        assert!(replayed.ends_with(b"] Band: A\n"), "{replayed:?}");
        replayed.clear();
        let count = stdout.replay(Stream::Stdout, &mut replayed, 0);
        assert_eq!(count, 0, "no line was asked for");
        assert!(replayed.is_empty(), "zero lines print nothing");
        drop(stdout);
        assert!(console.check().is_ok(), "memory output must succeed");
    }

    /// Run something that would wait forever if locks were taken out of order.
    fn assert_ends(work: impl FnOnce() + Send + 'static) {
        let (sender, ended) = mpsc::channel();
        drop(thread::spawn(move || {
            work();
            let _sent = sender.send(());
        }));
        assert_eq!(
            ended.recv_timeout(Duration::from_secs(10)),
            Ok(()),
            "a thread waits for a lock that is never released"
        );
    }

    #[test]
    fn a_message_may_print_while_it_is_formatted() {
        struct Chatty;
        impl fmt::Display for Chatty {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                crate::aeprintln!("inner message");
                formatter.write_str("outer message")
            }
        }
        assert_ends(|| crate::aeprintln!("{Chatty}"));
    }

    #[test]
    fn a_thread_that_holds_a_stream_can_print_while_another_waits() {
        assert_ends(|| {
            let held = io::stderr().lock();
            let waiting = thread::spawn(|| crate::aeprintln!("second message"));
            thread::sleep(Duration::from_millis(50));
            crate::aeprintln!("first message");
            drop(held);
            assert!(waiting.join().is_ok(), "the other thread panicked");
        });
    }
}
