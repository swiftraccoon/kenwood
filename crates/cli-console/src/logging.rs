//! Tracing events on stderr and in one file for each session.
//!
//! A program writes no events unless it is asked to: a [`Logging`] names a
//! filter for stderr, for a new file, for both or for none. A filter has the
//! form of the environment variable `RUST_LOG`, such as `info` or
//! `warn,kenwood_transport=trace`; [`EnvFilter`] documents it.
//!
//! # Files
//!
//! Each session writes a file of its own, named
//! `PROGRAM.log.YYYY-MM-DD-HHMMSS` after the program and the UTC time of its
//! start. A number follows when that name is taken. No file is overwritten,
//! shortened or removed.
//!
//! | System | Directory |
//! | --- | --- |
//! | macOS | `~/Library/Logs/PROGRAM` |
//! | Windows | `%LOCALAPPDATA%\PROGRAM\logs` |
//! | Others | `$XDG_STATE_HOME/PROGRAM`, or `~/.local/state/PROGRAM` |
//!
//! A log can hold callsigns, positions and messages. On Unix only the user can
//! read it: a new file has the mode 0600, and a new directory 0700. A directory
//! that exists keeps its mode. On Windows both get the permissions of the
//! directory that holds them.
//!
//! A thread of its own writes the file, so a slow disk does not delay the
//! program. It drops events when more than 128,000 wait. The file is therefore
//! a help for finding errors, not a complete record.

use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use time::OffsetDateTime;
use time::macros::format_description;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Layer as _, Registry, fmt};

use crate::{Stream, emit};

/// Highest number that is appended to the name of a log file.
const MAXIMUM_SUFFIX: u32 = 1_024;

/// Least severe event that a log records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum LogLevel {
    /// No events; there is no log.
    #[default]
    Off,
    /// Errors.
    Error,
    /// Warnings and errors.
    Warn,
    /// Changes of state and everything above.
    Info,
    /// Steps of an operation and everything above.
    Debug,
    /// Every event, with the bytes that were exchanged.
    Trace,
}

impl LogLevel {
    /// Filter for [`Logging`], or `None` for [`Off`](Self::Off).
    #[must_use]
    pub const fn filter(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Error => Some("error"),
            Self::Warn => Some("warn"),
            Self::Info => Some("info"),
            Self::Debug => Some("debug"),
            Self::Trace => Some("trace"),
        }
    }
}

/// Options `--log-level` and `--trace` of a program that logs on request.
///
/// ```no_run
/// use cli_console::logging::LogOptions;
/// use cli_console::{Exit, Stream, aprintln, run};
///
/// /// Listen to a radio.
/// #[derive(clap::Parser)]
/// struct Arguments {
///     #[command(flatten)]
///     log: LogOptions,
/// }
///
/// fn listen(arguments: Arguments) -> Result<(), std::io::Error> {
///     let log = arguments.log.start("listen");
///     log.announce(Stream::Stderr);
///     aprintln!("Band A: 146.520 megahertz");
///     Ok(())
/// }
///
/// fn main() -> Exit {
///     run(listen)
/// }
/// ```
#[cfg(feature = "clap")]
#[derive(Clone, Copy, Debug, clap::Args)]
pub struct LogOptions {
    /// Write a log of this session to a new file, at this level.
    ///
    /// The file is in `~/Library/Logs` on macOS, in `$XDG_STATE_HOME` or
    /// `~/.local/state` on Linux and in `%LOCALAPPDATA%` on Windows, in a
    /// directory with the name of the program. Its name has the UTC start time.
    /// Old files stay until you remove them. The log may lack events under
    /// heavy load.
    #[arg(long, value_enum, default_value_t, value_name = "LEVEL")]
    log_level: LogLevel,

    /// Write a log with every event, like `--log-level=trace`.
    #[arg(long)]
    trace: bool,
}

#[cfg(feature = "clap")]
impl LogOptions {
    /// Selected level; `--trace` comes before `--log-level`.
    #[must_use]
    pub const fn level(self) -> LogLevel {
        if self.trace {
            LogLevel::Trace
        } else {
            self.log_level
        }
    }

    /// Start the log that the options and the environment ask for.
    ///
    /// The options select the file, `RUST_LOG` selects the events on stderr;
    /// neither needs the other. `program` names the directory and the file.
    /// This prints nothing; the program calls [`Log::announce`].
    ///
    /// # Panics
    ///
    /// Panics like [`Logging::start`].
    pub fn start(self, program: &str) -> Log {
        Logging {
            stderr: environment_filter(),
            file: self.level().filter().map(str::to_owned),
        }
        .start(program)
    }
}

/// Filter in the environment variable `RUST_LOG`.
///
/// `None` if it is not set or not Unicode.
#[must_use]
pub fn environment_filter() -> Option<String> {
    std::env::var("RUST_LOG").ok()
}

/// Destinations of the tracing events of a program.
///
/// ```no_run
/// use cli_console::Stream;
/// use cli_console::logging::{LogLevel, Logging, environment_filter};
///
/// let log = Logging {
///     stderr: environment_filter(),
///     file: LogLevel::Debug.filter().map(str::to_owned),
/// }
/// .start("listen");
/// log.announce(Stream::Stderr);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Logging {
    /// Filter of the events that go to stderr, or `None` for no events there.
    pub stderr: Option<String>,
    /// Filter of the events that go to a new file, or `None` for no file.
    pub file: Option<String>,
}

impl Logging {
    /// Events on stderr only: the ones that `RUST_LOG` selects, or this filter
    /// if it is not set.
    ///
    /// This is for a program that runs for a long time without an operator,
    /// such as a server. Whoever starts it decides where its stderr goes.
    ///
    /// ```no_run
    /// use cli_console::logging::Logging;
    ///
    /// let _log = Logging::on_stderr("info").start("listen");
    /// ```
    #[must_use]
    pub fn on_stderr(filter: &str) -> Self {
        Self {
            stderr: Some(environment_filter().unwrap_or_else(|| filter.to_owned())),
            file: None,
        }
    }

    /// Send the events of this process to the destinations from now on.
    ///
    /// `program` names the directory and the file. Without a file, for the
    /// reason in [`Log::file`], the events still go to stderr if they were
    /// asked to.
    ///
    /// # Panics
    ///
    /// Panics if the process has a tracing subscriber already.
    pub fn start(self, program: &str) -> Log {
        let mut log = Log {
            file: None,
            worker: None,
        };
        let file_layer = self.file.and_then(|filter| {
            let (file, path) = match create(program) {
                Ok(created) => created,
                Err(error) => {
                    log.file = Some(Err(error));
                    return None;
                }
            };
            let (writer, worker) = tracing_appender::non_blocking(file);
            log.file = Some(Ok(path));
            log.worker = Some(worker);
            Some(
                fmt::layer()
                    .with_writer(writer)
                    .with_ansi(false)
                    .with_filter(EnvFilter::new(filter)),
            )
        });
        let stderr_layer = self.stderr.map(|filter| {
            fmt::layer()
                .with_writer(io::stderr)
                .with_ansi(false)
                .with_filter(EnvFilter::new(filter))
        });
        Registry::default()
            .with(stderr_layer)
            .with(file_layer)
            .init();
        log
    }
}

/// Running log of a program.
///
/// Dropping it writes the events that still wait for the file, for about a
/// second at most, and ends the file. `main` therefore keeps it until the end.
#[derive(Debug)]
#[must_use = "the log file ends when this is dropped"]
pub struct Log {
    file: Option<Result<PathBuf, LogFileError>>,
    worker: Option<WorkerGuard>,
}

impl Log {
    /// Path of the log file, or the reason why there is none.
    ///
    /// `None` if the [`Logging`] asked for no file.
    #[must_use]
    pub fn file(&self) -> Option<Result<&Path, &LogFileError>> {
        self.file
            .as_ref()
            .map(|file| file.as_ref().map(PathBuf::as_path))
    }

    /// Print the path of the log file, or a warning with the reason why there
    /// is none.
    ///
    /// The message is `Log file: PATH`, or `Warning: REASON. This session has
    /// no log file.` Nothing is printed if the [`Logging`] asked for no file.
    pub fn announce(&self, stream: Stream) {
        if let Some(message) = self.announcement() {
            emit(stream, format_args!("{message}"));
        }
    }

    fn announcement(&self) -> Option<String> {
        self.file().map(|file| match file {
            Ok(path) => format!("Log file: {}", path.display()),
            Err(error) => format!("Warning: {error}. This session has no log file."),
        })
    }
}

/// Reason why a session has no log file.
#[derive(Debug, thiserror::Error)]
pub enum LogFileError {
    /// The environment names no home or data directory.
    #[error("no log directory is known for this user")]
    NoDirectory,
    /// The log directory cannot be created.
    #[error("cannot create the log directory {}: {source}", path.display())]
    Directory {
        /// Directory that was asked for.
        path: PathBuf,
        /// Answer of the system.
        source: io::Error,
    },
    /// The file cannot be created, or all of its numbers are taken.
    #[error("cannot create the log file {}: {source}", path.display())]
    File {
        /// Path without a number.
        path: PathBuf,
        /// Answer of the system, or [`io::ErrorKind::AlreadyExists`].
        source: io::Error,
    },
}

/// Create the log directory and the file of a session that starts now.
fn create(program: &str) -> Result<(File, PathBuf), LogFileError> {
    let directory = directory(
        std::env::consts::OS,
        program,
        std::env::home_dir(),
        |name| std::env::var_os(name),
    )
    .ok_or(LogFileError::NoDirectory)?;
    create_in(&directory, program)
}

/// Create this directory, unless it exists, and the file of a session that
/// starts now.
fn create_in(directory: &Path, program: &str) -> Result<(File, PathBuf), LogFileError> {
    create_directory(directory).map_err(|source| LogFileError::Directory {
        path: directory.to_owned(),
        source,
    })?;
    let start = OffsetDateTime::now_utc()
        .format(format_description!(
            "[year]-[month]-[day]-[hour][minute][second]"
        ))
        .unwrap_or_else(|_| "session".to_owned());
    let path = directory.join(format!("{program}.log.{start}"));
    create_new(&path).map_err(|source| LogFileError::File { path, source })
}

/// Log directory of a program on an operating system named as in
/// [`std::env::consts::OS`].
fn directory(
    system: &str,
    program: &str,
    home: Option<PathBuf>,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    // An empty or relative path in the environment names no directory.
    let variable = |name| {
        variable(name)
            .map(PathBuf::from)
            .filter(|path| path.has_root())
    };
    match system {
        "macos" => Some(home?.join("Library").join("Logs").join(program)),
        "windows" => Some(variable("LOCALAPPDATA")?.join(program).join("logs")),
        _ => variable("XDG_STATE_HOME")
            .or_else(|| Some(home?.join(".local").join("state")))
            .map(|state| state.join(program)),
    }
}

/// Create a directory and those above it, as far as they do not exist yet. On
/// Unix only the user can use the new ones.
fn create_directory(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    let _builder = builder.recursive(true);
    #[cfg(unix)]
    let _builder = std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Create a file under this name, or under the name and the first free number.
/// On Unix only the user can use it.
///
/// Two sessions can start within one second. The system creates a file for one
/// of them only, so neither shortens the file of the other.
fn create_new(name: &Path) -> io::Result<(File, PathBuf)> {
    let mut options = OpenOptions::new();
    let _options = options.write(true).create_new(true);
    #[cfg(unix)]
    let _options = std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let numbered = (1..=MAXIMUM_SUFFIX).map(|number| {
        let mut name = name.as_os_str().to_owned();
        name.push(format!(".{number}"));
        PathBuf::from(name)
    });
    for path in std::iter::once(name.to_owned()).chain(numbered) {
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("the numbers up to {MAXIMUM_SUFFIX} are taken"),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;

    use super::*;
    use crate::accessibility::check_output;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn sessions_of_the_same_second_preserve_every_log() -> TestResult {
        let directory = tempfile::tempdir()?;
        let name = directory.path().join("listen.log.2026-09-04-030128");
        let mut paths = Vec::new();
        for session in ["first", "second", "third"] {
            let (mut file, path) = create_new(&name)?;
            file.write_all(session.as_bytes())?;
            paths.push(path);
        }
        assert_eq!(
            paths,
            [
                name,
                directory.path().join("listen.log.2026-09-04-030128.1"),
                directory.path().join("listen.log.2026-09-04-030128.2"),
            ],
            "a taken name gets the first free number"
        );
        for (path, session) in paths.iter().zip(["first", "second", "third"]) {
            assert_eq!(fs::read_to_string(path)?, session, "{}", path.display());
        }
        Ok(())
    }

    #[test]
    fn unrelated_io_errors_are_returned_without_creating_a_log() -> TestResult {
        let directory = tempfile::tempdir()?;
        let name = directory.path().join("missing").join("session.log");
        let result = create_new(&name);
        assert!(
            matches!(result, Err(ref error) if error.kind() == io::ErrorKind::NotFound),
            "a missing directory must remain a useful I/O error: {result:?}"
        );
        assert!(
            !name.exists(),
            "failed creation must not leave a log behind"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_can_read_a_log() -> TestResult {
        use std::os::unix::fs::PermissionsExt as _;

        let mode = |path: &Path| -> io::Result<String> {
            let mode = fs::metadata(path)?.permissions().mode();
            Ok(format!("{:o}", mode & 0o777))
        };
        let home = tempfile::tempdir()?;
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o755))?;
        let above = home.path().join("state");
        let directory = above.join("listen");
        let (_file, path) = create_in(&directory, "listen")?;
        let (_second, numbered) = create_new(&path)?;
        for (path, expected) in [
            (path.as_path(), "600"),
            (&numbered, "600"),
            (&directory, "700"),
            (&above, "700"),
            // It was there before.
            (home.path(), "755"),
        ] {
            assert_eq!(mode(path)?, expected, "{}", path.display());
        }

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o750))?;
        let (_file, _path) = create_in(&directory, "listen")?;
        assert_eq!(mode(&directory)?, "750", "what the user has set stays");
        Ok(())
    }

    #[test]
    fn an_announcement_names_the_file_or_the_reason() {
        let announcement = |file| Log { file, worker: None }.announcement();
        assert_eq!(announcement(None), None, "nobody asked for a file");
        for (file, message) in [
            (
                Ok(PathBuf::from("/logs/listen.log")),
                "Log file: /logs/listen.log",
            ),
            (
                Err(LogFileError::NoDirectory),
                "Warning: no log directory is known for this user. \
                 This session has no log file.",
            ),
        ] {
            assert!(check_output(message).is_ok(), "{message}");
            let printed = announcement(Some(file));
            assert_eq!(printed.as_deref(), Some(message), "the whole message");
        }
    }

    #[test]
    fn each_system_has_its_own_log_directory() {
        let logs = "/home/w1aw/Library/Logs/listen";
        let state = "/home/w1aw/.local/state/listen";
        for (system, variable, path) in [
            ("macos", None, logs),
            ("linux", None, state),
            ("linux", Some(("XDG_STATE_HOME", "/state")), "/state/listen"),
            // An empty or relative path names no directory.
            ("linux", Some(("XDG_STATE_HOME", "")), state),
            ("linux", Some(("XDG_STATE_HOME", "state")), state),
            (
                "windows",
                Some(("LOCALAPPDATA", "/local")),
                "/local/listen/logs",
            ),
        ] {
            let home = Some(PathBuf::from("/home/w1aw"));
            let found = directory(system, "listen", home, |asked| {
                let (_, value) = variable.filter(|(name, _)| *name == asked)?;
                Some(OsString::from(value))
            });
            assert_eq!(found, Some(path.into()), "{system} with {variable:?}");
        }
        for system in ["macos", "windows", "linux"] {
            let found = directory(system, "listen", None, |_| None);
            assert_eq!(found, None, "{system} without a home directory");
        }
    }

    #[test]
    fn a_level_names_its_filter() {
        assert_eq!(LogLevel::default().filter(), None, "a log is opt-in");
        for level in [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
            LogLevel::Trace,
        ] {
            let filter = level.filter().unwrap_or_default();
            assert_eq!(
                EnvFilter::new(filter)
                    .max_level_hint()
                    .map(|hint| hint.to_string()),
                Some(filter.to_owned()),
                "{level:?}"
            );
        }
    }

    #[cfg(feature = "clap")]
    #[test]
    fn trace_comes_before_the_level() -> TestResult {
        use clap::Parser;

        #[derive(Parser)]
        struct Arguments {
            #[command(flatten)]
            log: LogOptions,
        }
        for (arguments, level) in [
            (&["listen"][..], LogLevel::Off),
            (&["listen", "--log-level", "info"], LogLevel::Info),
            (&["listen", "--trace"], LogLevel::Trace),
            (
                &["listen", "--trace", "--log-level", "off"],
                LogLevel::Trace,
            ),
        ] {
            assert_eq!(
                Arguments::try_parse_from(arguments)?.log.level(),
                level,
                "{arguments:?}"
            );
        }
        Ok(())
    }
}
