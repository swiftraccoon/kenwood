//! What a session waits for at its prompt: a line, or a signal.

use std::io::{self, IsTerminal as _};

use cli_console::signals::EndSignals;
use cli_console::{Exit, Signal};

/// What came at the prompt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Line(String),
    /// The session has to end, and then the program ends like this.
    End(Exit),
}

/// Wait for `line` or for a signal. After a signal nobody waits for the line
/// any more.
///
/// # Errors
///
/// Returns the error of `line`.
pub(crate) async fn next<E>(
    line: impl Future<Output = Result<Option<String>, E>>,
    signals: &mut EndSignals,
) -> Result<Input, E> {
    tokio::select! {
        biased;
        signal = signals.recv() => {
            Ok(Input::End(exit_after(signal, io::stdin().is_terminal())))
        }
        line = line => Ok(line?.map_or(Input::End(Exit::Success), Input::Line)),
    }
}

/// How the program ends after a signal. At a terminal, Ctrl-C is like `quit`,
/// also if it comes as a signal, which it does with a `TERM` such as `dumb`.
const fn exit_after(signal: Signal, at_terminal: bool) -> Exit {
    match signal {
        Signal::Interrupt if at_terminal => Exit::Success,
        _ => Exit::Signal(signal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn only_ctrl_c_at_a_terminal_is_like_quit() {
        for signal in [Signal::Hangup, Signal::Interrupt, Signal::Terminate] {
            assert_eq!(exit_after(signal, false), Exit::Signal(signal));
        }
        assert_eq!(exit_after(Signal::Interrupt, true), Exit::Success);
        for signal in [Signal::Hangup, Signal::Terminate] {
            assert_eq!(exit_after(signal, true), Exit::Signal(signal));
        }
    }

    #[tokio::test]
    async fn a_line_its_end_and_its_error_come_through() -> TestResult {
        let mut signals = EndSignals::with_hangup()?;
        let line = async { Ok::<_, &str>(Some("status".to_owned())) };
        assert_eq!(
            next(line, &mut signals).await,
            Ok(Input::Line("status".to_owned()))
        );
        let end = async { Ok::<_, &str>(None) };
        assert_eq!(
            next(end, &mut signals).await,
            Ok(Input::End(Exit::Success)),
            "Ctrl-D"
        );
        let error = async { Err("no terminal") };
        assert_eq!(next(error, &mut signals).await, Err("no terminal"));
        Ok(())
    }
}
