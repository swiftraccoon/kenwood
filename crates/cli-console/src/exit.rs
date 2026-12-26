//! End of a program.

use std::error::Error;
use std::fmt;
use std::process::{ExitCode, Termination};

use crate::{OutputError, aeprintln, check};

/// How a program ended; `main` returns it.
///
/// | Code | Meaning |
/// | --- | --- |
/// | 0 | [`Success`](Self::Success) |
/// | 1 | [`Failure`](Self::Failure) |
/// | 2 | [`Usage`](Self::Usage) |
/// | 3 | [`Different`](Self::Different) |
/// | 129, 130, 143 | [`Signal`](Self::Signal) |
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exit {
    /// The program did what it was asked for.
    Success,
    /// The program could not do all of it, or could not print the result.
    Failure,
    /// The command line is wrong and nothing was done.
    Usage,
    /// A comparison found differences.
    Different,
    /// The program ended because of a signal.
    Signal(Signal),
}

impl Exit {
    /// Exit code of the process.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failure => 1,
            Self::Usage => 2,
            Self::Different => 3,
            Self::Signal(signal) => 128 + signal.number(),
        }
    }
}

impl From<()> for Exit {
    /// Success, for a program that has no other result.
    fn from((): ()) -> Self {
        Self::Success
    }
}

impl Termination for Exit {
    fn report(self) -> ExitCode {
        ExitCode::from(self.code())
    }
}

/// Request from outside to end a program.
///
/// Displayed as `hangup`, `interrupt` or `termination`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    /// The terminal is gone; `SIGHUP` on Unix.
    Hangup,
    /// The operator pressed Ctrl-C; `SIGINT` on Unix.
    Interrupt,
    /// Another program or the system asked for the end; `SIGTERM` on Unix.
    Terminate,
}

impl Signal {
    /// Number of the signal on Unix.
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::Hangup => 1,
            Self::Interrupt => 2,
            Self::Terminate => 15,
        }
    }
}

impl fmt::Display for Signal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Hangup => "hangup",
            Self::Interrupt => "interrupt",
            Self::Terminate => "termination",
        })
    }
}

/// Report the result of a program and return how it ended.
///
/// An error is printed on stderr as `Error: ` and its text, followed by the
/// text of each [source](Error::source) that the message does not contain yet.
/// White space at the end of a text is left out. An error ends the program with
/// [`Exit::Failure`].
///
/// A failure of [`check`] is an error like any other: a program whose output
/// nobody could read has not succeeded, whatever its result says.
///
/// ```
/// use cli_console::{Exit, finish};
/// fn count(text: &str) -> Result<usize, std::num::ParseIntError> {
///     text.parse()
/// }
/// assert_eq!(finish(count("7").map(drop)), Exit::Success);
/// assert_eq!(finish(count("seven").map(drop)), Exit::Failure);
/// ```
pub fn finish<T, E>(result: Result<T, E>) -> Exit
where
    T: Into<Exit>,
    E: Into<Box<dyn Error + Send + Sync>>,
{
    let (errors, exit) = conclude(result.map(Into::into).map_err(Into::into), check());
    for error in errors {
        aeprintln!("Error: {error}");
    }
    exit
}

/// Messages of the errors to print, and the end that they lead to.
fn conclude(
    result: Result<Exit, Box<dyn Error + Send + Sync>>,
    output: Result<(), OutputError>,
) -> (Vec<String>, Exit) {
    let (mut errors, mut exit) = match result {
        Ok(exit) => (Vec::new(), exit),
        Err(error) => (vec![with_causes(error.as_ref())], Exit::Failure),
    };
    if let Err(failure) = output {
        exit = Exit::Failure;
        let failure = with_causes(&failure);
        // The program may have ended because of this failure.
        if !errors.iter().any(|error| error.contains(&failure)) {
            errors.push(failure);
        }
    }
    (errors, exit)
}

/// Text of an error and of each cause that the text does not contain yet.
fn with_causes(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string().trim_end().to_owned();
    let mut cause = error.source();
    while let Some(error) = cause {
        let detail = error.to_string();
        let detail = detail.trim_end();
        if !text.contains(detail) {
            text.push_str(": ");
            text.push_str(detail);
        }
        cause = error.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::Stream;

    #[derive(Debug, thiserror::Error)]
    enum Failure {
        #[error("cannot read the backup")]
        Silent(#[source] io::Error),
        #[error("cannot read the backup: {0}")]
        Verbose(#[source] io::Error),
        #[error("cannot restore the radio")]
        Nested(#[source] Box<Self>),
    }

    fn closed() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "closed sink")
    }

    #[test]
    fn every_cause_is_named_once() {
        for (error, message) in [
            (
                Failure::Silent(closed()),
                "cannot read the backup: closed sink",
            ),
            (
                Failure::Verbose(closed()),
                "cannot read the backup: closed sink",
            ),
            (
                Failure::Nested(Box::new(Failure::Silent(closed()))),
                "cannot restore the radio: cannot read the backup: closed sink",
            ),
            (
                Failure::Nested(Box::new(Failure::Verbose(closed()))),
                "cannot restore the radio: cannot read the backup: closed sink",
            ),
            (
                Failure::Verbose(io::Error::other("line 1:\n  |\n  ^\n")),
                "cannot read the backup: line 1:\n  |\n  ^",
            ),
            (
                Failure::Silent(io::Error::other("line 1:\n  |\n  ^\n")),
                "cannot read the backup: line 1:\n  |\n  ^",
            ),
        ] {
            let description = format!("{error:?}");
            assert_eq!(
                conclude(Err(error.into()), Ok(())),
                (vec![message.to_owned()], Exit::Failure),
                "{description}"
            );
        }
    }

    #[test]
    fn a_result_passes_when_the_output_was_written() {
        for exit in [
            Exit::Success,
            Exit::Usage,
            Exit::Different,
            Exit::Signal(Signal::Interrupt),
        ] {
            assert_eq!(conclude(Ok(exit), Ok(())), (Vec::new(), exit), "{exit:?}");
        }
    }

    #[test]
    fn a_result_that_nobody_could_read_is_a_failure() {
        for exit in [Exit::Success, Exit::Different] {
            let output = OutputError::new(Stream::Stdout, closed());
            assert_eq!(
                conclude(Ok(exit), Err(output)),
                (
                    vec!["stdout output failed: closed sink".to_owned()],
                    Exit::Failure
                ),
                "{exit:?}"
            );
        }
    }

    #[test]
    fn an_output_failure_is_reported_beside_another_error_but_not_twice() {
        let output = OutputError::new(Stream::Stdout, closed());
        let (errors, exit) = conclude(
            Err(Failure::Silent(io::Error::other("no such page")).into()),
            Err(output.clone()),
        );
        assert_eq!(
            errors,
            [
                "cannot read the backup: no such page",
                "stdout output failed: closed sink"
            ],
            "two failures with different causes"
        );
        assert_eq!(exit, Exit::Failure, "the program failed");
        // A step of the program checked the output and ended because of it.
        let (errors, exit) = conclude(Err(output.clone().into()), Err(output));
        assert_eq!(errors, ["stdout output failed: closed sink"], "one failure");
        assert_eq!(exit, Exit::Failure, "the program ended because of it");
    }

    #[test]
    fn each_end_has_its_own_code() {
        let codes = [
            (Exit::Success, 0),
            (Exit::Failure, 1),
            (Exit::Usage, 2),
            (Exit::Different, 3),
            (Exit::Signal(Signal::Hangup), 129),
            (Exit::Signal(Signal::Interrupt), 130),
            (Exit::Signal(Signal::Terminate), 143),
        ];
        for (exit, code) in codes {
            assert_eq!(exit.code(), code, "{exit:?}");
            assert_eq!(exit.report(), ExitCode::from(code), "{exit:?}");
        }
    }
}
