# cli-console

What command-line programs do beside their own task, in one place for Rust 1.99
and later: print and wrap lines, escape control characters, repeat earlier
lines, write a log file, read variables from a file, take Ctrl-C and SIGTERM,
and end with an error message and an exit code.

## A program

```rust
use cli_console::{Exit, Layout, Settings, aprintln, configure, finish};

fn run() -> Result<(), std::num::ParseIntError> {
    let hertz = "146520000".parse()?;
    aprintln!("Band A: {}", cli_console::accessibility::megahertz(hertz));
    Ok(())
}

fn main() -> Exit {
    configure(Settings {
        layout: Layout::Ascii,
        ..Settings::default()
    });
    finish(run())
}
```

`configure` selects how the process prints. `aprintln!` prints a message on
stdout and `aeprintln!` one on stderr; both take the arguments of `format!`.
`finish` prints the error of a failed program with its causes, checks that the
output was written, and returns the exit code for `main`.

The settings and the two streams belong to the process, like those of
`println!`. A library therefore leaves printing to its callers.
`Layout::render` returns the lines of a message without printing them.

## Lines

| Layout | Text | Width | A longer line |
| --- | --- | --- | --- |
| `Unwrapped` (default) | Unicode | any | stays one line |
| `Wrapped` | Unicode | 80 characters | wraps between words |
| `Ascii` | printable ASCII | 80 bytes | breaks between words and goes on after `Continued: ` |

LF starts a new line in each layout. Other control characters appear as escapes
such as `\u{1b}`, so text from a file, a device or the network cannot control
the terminal. `Ascii` escapes all characters outside of ASCII, too, and
`Unwrapped` leaves tabs alone.

`Settings::timestamps` puts the time of day before every line, in UTC or with a
fixed offset, as in `[14:32:07] Status: ready`. `Settings::history` keeps the
latest lines of stdout, and `replay` prints them again.

## Closed and failed output

`println!` panics when nobody reads the output any more, as in `program | head`.
Here the first failed write or flush silences the stream and is kept. The other
stream goes on, `check` returns the failure at any time, and `finish` turns it
into an error message on stderr and exit code 1.

## Exit codes

| Code | `Exit` | Meaning |
| --- | --- | --- |
| 0 | `Success` | The program did what it was asked for. |
| 1 | `Failure` | It could not do all of it, or could not print the result. |
| 2 | `Usage` | The command line is wrong and nothing was done. |
| 3 | `Different` | A comparison found differences. |
| 128 + n | `Signal` | Signal n ended the program. |

## Programs on Tokio

`runtime::Runtime` takes the place of `#[tokio::main]` and ends within a second.
`#[tokio::main]` waits at the end for a name lookup that hangs, and the program
goes on after Ctrl-C.

## Ctrl-C and SIGTERM

`signals::EndSignals` hands both to a program on Tokio, so that it can save what
is open before it ends. launchd and systemd stop a service with SIGTERM. Make
one `EndSignals` before the work that must not be cut off: from then on neither
signal ends the process, and one that comes while nobody waits is kept.

`EndSignals::with_hangup` also takes SIGHUP, which comes when the terminal is
closed. It is for a program that somebody uses in a terminal and that has
something to put back, such as the mode of a radio.

While a line editor waits for a key, the terminal has no echo. `prompt::Prompt`
puts the terminal back when a signal ends the wait for a line.

## Screen readers

`accessibility` has 14 rules for output that a screen reader reads line by line,
such as units in words and `Error: ` before an error. `check_output` tests
captured output against the eight rules that text alone can break. These are
rules of this workspace and no certificate.

## Tests of a program

`testing::closed_pipe` is an output that nobody reads, for a test that starts
the program, and `testing::final_error` returns the message of a program that
ended with an error. `testing::Program` runs a program while the test goes on:
the test can wait for a line of its log, send it a signal and wait for its end.
No test can start a program that opens a window, so a test runs the parts that
end it, and sends itself the signal with `testing::raise`.
`testing::parse_commands` gives every command that a README shows to the parser
of the program and returns the first one that it refuses.

## Features

All are off by default.

| Feature | Adds |
| --- | --- |
| `clap` | `run`, `parse` and `explain`, which print help and usage errors like other messages, and `testing::parse_commands` |
| `env-file` | `variables`, which reads paths and secrets from the environment and from a file such as `.env` |
| `logging` | `logging`, which sends `tracing` events to stderr and to a file per session |
| `prompt` | `prompt`, an editor of lines whose wait can be cancelled |
| `runtime` | `runtime`, a Tokio runtime that ends within a second |
| `signals` | `signals`, which hands Ctrl-C and SIGTERM to a program on Tokio |

With `clap`, `logging::LogOptions` provides the options `--log-level` and
`--trace`, and `variables::EnvFile` the option `--env`.
