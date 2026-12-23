//! Command line of a program.

use std::error::Error;

use clap::Parser;

use crate::{Exit, aeprintln, aprintln, finish};

/// Run a program with its command line and report how it ended.
///
/// This is all that `main` does in a program with the default
/// [`Settings`](crate::Settings): it calls [`parse`], the program and
/// [`finish`].
///
/// ```no_run
/// use cli_console::{Exit, aprintln, run};
///
/// /// Greet somebody.
/// #[derive(clap::Parser)]
/// struct Arguments {
///     /// Name of the person to greet.
///     name: String,
/// }
///
/// fn greet(arguments: Arguments) -> Result<(), std::io::Error> {
///     aprintln!("Hello, {}.", arguments.name);
///     Ok(())
/// }
///
/// fn main() -> Exit {
///     run(greet)
/// }
/// ```
pub fn run<C, T, E>(program: impl FnOnce(C) -> Result<T, E>) -> Exit
where
    C: Parser,
    T: Into<Exit>,
    E: Into<Box<dyn Error + Send + Sync>>,
{
    match parse() {
        Ok(arguments) => finish(program(arguments)),
        Err(exit) => exit,
    }
}

/// Read the command line of this process.
///
/// Prints help, the version or what is wrong with the command line with
/// [`explain`]. A program with a limited line width therefore calls
/// [`configure`](crate::configure) first.
///
/// # Errors
///
/// Returns how the program ends when there is nothing to run.
pub fn parse<C: Parser>() -> Result<C, Exit> {
    C::try_parse().map_err(|error| explain(&error))
}

/// Print what a parser returned instead of arguments, and return how the
/// program ends.
///
/// Help and the version go to stdout, and what is wrong with a command line
/// goes to stderr. Both follow the [`Settings`](crate::Settings) of the process
/// and have no color.
///
/// The result is [`Exit::Success`] after help or the version,
/// [`Exit::Failure`] if that text could not be written, and [`Exit::Usage`]
/// after a wrong command line.
///
/// [`parse`] calls this for the command line of the process. A program calls it
/// for a parser of its own, such as that of one command, and for a mistake that
/// only the program can find:
///
/// ```
/// use clap::Parser as _;
/// use clap::error::ErrorKind;
/// use cli_console::{Exit, explain};
///
/// #[derive(Debug, PartialEq, clap::Parser)]
/// struct Tune {
///     #[arg(long)]
///     band: char,
/// }
///
/// let tune = |words: &[&str]| {
///     Tune::try_parse_from(words).map_err(|error| explain(&error))
/// };
/// assert_eq!(tune(&["tune", "--band", "A"]), Ok(Tune { band: 'A' }));
/// assert_eq!(tune(&["tune", "--bend", "A"]), Err(Exit::Usage));
/// assert_eq!(tune(&["tune", "--help"]), Err(Exit::Success));
///
/// let mistake = clap::Error::raw(ErrorKind::ValueValidation, "no band C");
/// assert_eq!(explain(&mistake), Exit::Usage);
/// ```
#[must_use = "the program ends with this"]
pub fn explain(error: &clap::Error) -> Exit {
    let text = error.to_string();
    let text = text.trim_end();
    if error.exit_code() == 0 {
        aprintln!("{text}");
        return finish(Ok::<(), clap::Error>(()));
    }
    match text.strip_prefix("error: ") {
        Some(text) => aeprintln!("Error: {text}"),
        None => aeprintln!("{text}"),
    }
    Exit::Usage
}
