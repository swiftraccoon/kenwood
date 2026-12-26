//! Support for the tests of a program.

use std::io;
use std::process::{Output, Stdio};

use crate::Exit;

/// Message of the error that ended a program.
///
/// `output` is what a test got from a program that it started. The program must
/// have ended with this exit, printed nothing on stdout, and printed one error
/// and nothing else on stderr, as [`finish`](crate::finish) does. The message
/// is the text after `Error: ` without the last line break.
///
/// ```no_run
/// use std::process::Command;
/// use cli_console::Exit;
/// use cli_console::testing::final_error;
/// let output = Command::new("listen").args(["--file", "call.bin"]).output()?;
/// let error = final_error(&output, Exit::Failure)?;
/// assert!(error.starts_with("cannot open call.bin: "), "{error}");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns a description of the output if the program did anything else.
pub fn final_error(output: &Output, exit: Exit) -> Result<String, String> {
    let ended = output.status.code() == Some(exit.code().into());
    std::str::from_utf8(&output.stderr)
        .ok()
        .and_then(|text| text.strip_prefix("Error: ")?.strip_suffix('\n'))
        .filter(|error| ended && output.stdout.is_empty() && !error.contains("\nError: "))
        .map(str::to_owned)
        .ok_or_else(|| format!("expected code {} and one error: {output:?}", exit.code()))
}

/// Output stream that nobody reads, as after `head` in `program | head` ended.
///
/// Every write to it fails, from the first one. A program must notice that,
/// report a failure and not panic:
///
/// ```no_run
/// use std::process::Command;
/// use cli_console::Exit;
/// use cli_console::testing::{closed_pipe, final_error};
/// let mut listen = Command::new("listen");
/// let output = listen.arg("--help").stdout(closed_pipe()?).output()?;
/// let error = final_error(&output, Exit::Failure)?;
/// assert!(error.starts_with("stdout output failed: "), "{error}");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns the error of the system if it cannot create the stream.
#[cfg(unix)]
pub fn closed_pipe() -> io::Result<Stdio> {
    use std::net::Shutdown;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let (writer, reader) = UnixStream::pair()?;
    // Closing the reader is not enough. A process that another thread starts
    // just now can inherit it on systems that mark it as close-on-exec in a
    // second step, such as macOS, and then writes succeed until it ends.
    writer.shutdown(Shutdown::Write)?;
    drop(reader);
    Ok(OwnedFd::from(writer).into())
}

/// Output stream that nobody reads, as after `head` in `program | head` ended.
///
/// Every write to it fails, from the first one.
///
/// # Errors
///
/// Returns the error of the system if it cannot create the stream.
#[cfg(not(unix))]
pub fn closed_pipe() -> io::Result<Stdio> {
    let (reader, writer) = io::pipe()?;
    drop(reader);
    Ok(writer.into())
}

/// Command lines of `program` that a Markdown text shows, split into words.
///
/// These are the lines in fenced code blocks that start with the name of the
/// program or with `cargo run -p PROGRAM --`. Each result begins with the name.
///
/// As in a shell, a line that ends with a backslash goes on in the next one,
/// white space separates words, single or double quotes keep it in a word, and
/// a word that starts with `#` begins a comment. Every other character stands
/// for itself.
///
/// ```
/// use cli_console::testing::commands;
/// let readme = "Name a band:\n```sh\ntune --name 'Base Camp'\n```";
/// assert_eq!(commands(readme, "tune"), [["tune", "--name", "Base Camp"]]);
/// ```
#[must_use]
pub fn commands(markdown: &str, program: &str) -> Vec<Vec<String>> {
    let mut in_block = false;
    let mut commands = Vec::new();
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("```") {
            in_block = !in_block;
        } else if in_block {
            let mut line = line.to_owned();
            while line.ends_with('\\') {
                line.truncate(line.len() - 1);
                line.push_str(lines.next().unwrap_or_default());
            }
            commands.extend(command(words(&line), program));
        }
    }
    commands
}

/// Words of a line of a shell script, without their quotes and a comment.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for character in line.chars() {
        match quote {
            Some(end) if end == character => quote = None,
            None if matches!(character, '"' | '\'') => {
                quote = Some(character);
                // Quotes with nothing between them are a word, too.
                word = Some(word.unwrap_or_default());
            }
            None if character.is_whitespace() => words.extend(word.take()),
            None if character == '#' && word.is_none() => break,
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
}

/// Name and arguments of the program that these words of a shell command start.
fn command(mut words: Vec<String>, program: &str) -> Option<Vec<String>> {
    if words.first()? == program {
        return Some(words);
    }
    if !matches!(words.as_slice(), [cargo, run, ..] if cargo == "cargo" && run == "run") {
        return None;
    }
    let options = words.iter().position(|word| word == "--");
    let arguments = words.split_off(options.unwrap_or(words.len()));
    let package = words
        .windows(2)
        .any(|option| matches!(option, [flag, name] if flag == "-p" && name == program));
    package.then(|| {
        std::iter::once(program.to_owned())
            .chain(arguments.into_iter().skip(1))
            .collect()
    })
}

/// Give each command that a Markdown text shows to the parser of its program.
///
/// A program tests its README with this, so that a renamed option does not stay
/// in the text. [`commands`] says which lines are commands; the name of the
/// program is the one in the help text of the parser.
///
/// ```
/// use cli_console::testing::parse_commands;
///
/// #[derive(Debug, PartialEq, clap::Parser)]
/// #[command(name = "tune")]
/// struct Arguments {
///     #[arg(long)]
///     band: char,
/// }
///
/// let shown = parse_commands::<Arguments>("```\ntune --band A\n```")?;
/// assert_eq!(shown, [Arguments { band: 'A' }]);
/// assert!(parse_commands::<Arguments>("```\ntune --bend A\n```").is_err());
/// # Ok::<(), String>(())
/// ```
///
/// # Errors
///
/// Returns the first command that the parser refuses with its message, or a
/// message that the text shows no command.
#[cfg(feature = "clap")]
pub fn parse_commands<C: clap::Parser>(markdown: &str) -> Result<Vec<C>, String> {
    let program = C::command();
    let commands = commands(markdown, program.get_name());
    if commands.is_empty() {
        return Err(format!(
            "the text shows no command of {}",
            program.get_name()
        ));
    }
    commands
        .into_iter()
        .map(|command| {
            C::try_parse_from(&command).map_err(|error| format!("{}: {error}", command.join(" ")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn commands_are_lines_of_code_blocks_that_start_the_program() {
        let text = concat!(
            "tune --band A is prose.\n",
            "```sh\n",
            "tune --band A # the main band\n",
            "  tune   --band B#1\n",
            "tuner --band C\n",
            "RUST_LOG=trace tune\n",
            "```\n",
            "tune after the block\n",
            "```text\n",
            "tune\n",
            "tune --band \\\n",
            "    D --step \\\n",
            "    5\n",
            "```\n",
        );
        assert_eq!(
            commands(text, "tune"),
            [
                vec!["tune", "--band", "A"],
                vec!["tune", "--band", "B#1"],
                vec!["tune"],
                vec!["tune", "--band", "D", "--step", "5"],
            ],
            "prose, comments, other programs and prefixed commands are left out"
        );
        assert!(
            commands("tune\n", "tune").is_empty(),
            "a text without a code block shows no command"
        );
    }

    #[test]
    fn a_command_can_start_the_program_with_cargo() {
        let text = concat!(
            "```sh\n",
            "cargo run -p tune\n",
            "cargo run --release -p tune -- --band A -- 5\n",
            "cargo run -p listen -- -p tune\n",
            "cargo test -p tune\n",
            "```\n",
        );
        assert_eq!(
            commands(text, "tune"),
            [vec!["tune"], vec!["tune", "--band", "A", "--", "5"]],
            "cargo's own words are left out"
        );
    }

    #[test]
    fn a_command_that_ends_with_the_text_is_complete() {
        assert_eq!(
            commands("```\ntune \\", "tune"),
            [["tune"]],
            "no line follows the backslash"
        );
    }

    #[test]
    fn quotes_keep_white_space_in_a_word() {
        let text = concat!(
            "```sh\n",
            "tune --name \"Base Camp\" --note 'say \"hi\"' --title=\"A \"'B' ''\n",
            "tune 'not closed\n",
            "```\n",
        );
        assert_eq!(
            commands(text, "tune"),
            [
                vec![
                    "tune",
                    "--name",
                    "Base Camp",
                    "--note",
                    "say \"hi\"",
                    "--title=A B",
                    "",
                ],
                vec!["tune", "not closed"],
            ],
            "the quotes themselves are left out"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_final_error_is_alone_and_has_its_exit_code() {
        use std::os::unix::process::ExitStatusExt as _;
        use std::process::ExitStatus;

        let output = |code: i32, stdout: &str, stderr: &str| Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        for (text, message) in [
            ("Error: no such file\n", "no such file"),
            ("Error: line 1:\n  ^\n", "line 1:\n  ^"),
        ] {
            assert_eq!(
                final_error(&output(1, "", text), Exit::Failure).as_deref(),
                Ok(message),
                "{text:?}"
            );
        }
        for other in [
            output(0, "", "Error: no such file\n"),
            output(2, "", "Error: no such file\n"),
            output(1, "146.520\n", "Error: no such file\n"),
            output(1, "", ""),
            output(1, "", "no such file\n"),
            output(1, "", "opened\nError: no such file\n"),
            output(1, "", "Error: no such file\nError: no such file\n"),
            output(1, "", "Error: no such file"),
        ] {
            let result = final_error(&other, Exit::Failure);
            assert!(result.is_err(), "{other:?}");
        }
    }

    #[test]
    fn a_program_cannot_write_to_a_closed_pipe() -> io::Result<()> {
        // A test program prints the names of its tests on request.
        let list = |stdout: Stdio| {
            Command::new(std::env::current_exe()?)
                .arg("--list")
                .stdout(stdout)
                .stderr(Stdio::null())
                .status()
        };
        assert!(list(Stdio::null())?.success(), "the list itself works");
        assert!(!list(closed_pipe()?)?.success(), "the write must fail");
        Ok(())
    }
}
