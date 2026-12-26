//! The question before a transmission.
//!
//! In a script or behind a pipe nobody can answer, so the program refuses
//! there. The next line of the script stays the next command.

use std::error::Error;
use std::fmt;
use std::io::{self, BufRead, Read as _};
use std::sync::{Mutex, MutexGuard, OnceLock};

use cli_console::aprintln;

/// The answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Confirmation {
    /// `y` or `yes`, or the program does not have to ask.
    Approved,
    /// Anything else.
    Declined,
    /// The input ended.
    EndOfInput,
    /// Nobody can answer, because the commands come from a script.
    ScriptRefused,
}

impl Confirmation {
    /// Whether the transmission may start.
    #[must_use]
    pub(crate) const fn is_approved(self) -> bool {
        matches!(self, Self::Approved)
    }
}

/// Why there is no answer. Nothing may be transmitted then.
#[derive(Debug)]
pub(crate) enum ConfirmationError {
    /// The answer could not be read.
    Input(io::Error),
    /// The question could not be printed.
    Output(cli_console::OutputError),
    /// The answer has more than 64 bytes with its line end.
    ResponseTooLong,
}

impl fmt::Display for ConfirmationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => write!(f, "the answer could not be read: {error}"),
            Self::Output(error) => write!(f, "the question could not be printed: {error}"),
            Self::ResponseTooLong => f.write_str("the answer is longer than 64 bytes"),
        }
    }
}

impl Error for ConfirmationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            Self::Output(error) => Some(error),
            Self::ResponseTooLong => None,
        }
    }
}

#[derive(Debug)]
struct Configuration {
    required: bool,
    script: bool,
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            required: true,
            script: false,
        }
    }
}

fn configuration() -> MutexGuard<'static, Configuration> {
    static CONFIGURATION: OnceLock<Mutex<Configuration>> = OnceLock::new();
    CONFIGURATION
        .get_or_init(|| Mutex::new(Configuration::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the program asks before a transmission.
#[must_use]
pub(crate) fn is_required() -> bool {
    configuration().required
}

/// Ask before a transmission, or not.
pub(crate) fn set_required(required: bool) {
    configuration().required = required;
}

/// The commands come from a script, so nobody can answer.
pub(crate) fn set_script_mode(enabled: bool) {
    configuration().script = enabled;
}

/// Ask whether to transmit, if the program has to ask.
///
/// A script gets `Confirmation::ScriptRefused`, and nothing is read. An answer
/// with more than 64 bytes is read to the end of its line and is an error.
///
/// # Errors
///
/// The question could not be printed, or the answer not be read.
pub(crate) fn tx_confirm() -> Result<Confirmation, ConfirmationError> {
    let (required, script) = {
        let config = configuration();
        (config.required, config.script)
    };
    if !required {
        return Ok(Confirmation::Approved);
    }
    if script {
        aprintln!("Error: transmit commands require --yes in script mode.");
        return Ok(Confirmation::ScriptRefused);
    }
    aprintln!("Confirm transmit? Type yes or y to proceed; anything else cancels.");
    cli_console::check().map_err(ConfirmationError::Output)?;
    let result = read_answer(&mut io::stdin().lock())?;
    match result {
        Confirmation::Declined => aprintln!("Transmission cancelled."),
        Confirmation::EndOfInput => aprintln!("Input ended; transmission cancelled."),
        Confirmation::Approved | Confirmation::ScriptRefused => {}
    }
    Ok(result)
}

fn read_answer(reader: &mut impl BufRead) -> Result<Confirmation, ConfirmationError> {
    let mut response = String::new();
    let read = reader
        .by_ref()
        .take(65)
        .read_line(&mut response)
        .map_err(ConfirmationError::Input)?;
    if read == 0 {
        return Ok(Confirmation::EndOfInput);
    }
    if read > 64 {
        if !response.ends_with('\n') {
            let _drained = reader.skip_until(b'\n').map_err(ConfirmationError::Input)?;
        }
        return Err(ConfirmationError::ResponseTooLong);
    }
    let response = response.trim();
    Ok(
        if response.eq_ignore_ascii_case("y") || response.eq_ignore_ascii_case("yes") {
            Confirmation::Approved
        } else {
            Confirmation::Declined
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn approval_decline_and_eof_are_distinct() -> TestResult {
        assert_eq!(read_answer(&mut &b"YES\n"[..])?, Confirmation::Approved);
        assert_eq!(read_answer(&mut &b"n\n"[..])?, Confirmation::Declined);
        assert_eq!(read_answer(&mut &b""[..])?, Confirmation::EndOfInput);
        assert_eq!(read_answer(&mut &b"\n"[..])?, Confirmation::Declined);
        Ok(())
    }

    #[test]
    fn long_response_drains_its_line_but_keeps_the_next_command() -> TestResult {
        let input = format!("{}\nnext command\n", "y".repeat(100));
        let mut reader = io::Cursor::new(input);
        let result = read_answer(&mut reader);
        assert!(
            matches!(result, Err(ConfirmationError::ResponseTooLong)),
            "{result:?}"
        );
        let mut remaining = String::new();
        let _read = reader.read_line(&mut remaining)?;
        assert_eq!(remaining, "next command\n");
        Ok(())
    }

    #[test]
    fn input_failure_retains_its_io_source() {
        #[derive(Debug)]
        struct FailedReader;

        impl io::Read for FailedReader {
            fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "lost input"))
            }
        }

        let mut reader = io::BufReader::new(FailedReader);
        let result = read_answer(&mut reader);
        assert!(
            matches!(result, Err(ConfirmationError::Input(ref error))
            if error.kind() == io::ErrorKind::BrokenPipe),
            "{result:?}"
        );
    }
}
