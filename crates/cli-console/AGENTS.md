# cli-console

Printed lines, log files, variables, signals and exit codes for every
command-line program of the workspace. Leaf crate: no workspace path
dependencies.

## Commands

```bash
cargo test -p cli-console                  # what every program uses
cargo test -p cli-console --all-features   # with all that is optional
cargo clippy -p cli-console --all-targets --all-features -- -D warnings
```

## Rules

- Text about one radio, command or file format stays in its program. This crate
  takes plain numbers and strings and names no model.
- `thiserror` is the only dependency without a feature. The dependencies for
  argument parsing, logging and the prompt, and Tokio, are optional.
- The tests of `prompt::Prompt` need a program in a terminal. They are in
  `crates/thd75-repl/tests/terminal`, so run them after a change of it.
- `Layout::Ascii` is the contract of the TH-D75 programs and `Layout::Wrapped`
  that of the TM-D750 REPL. Scripts read `Layout::Unwrapped`. A change to one of
  them changes what users hear, copy or parse; the tests in `src/layout.rs` pin
  each one.
- Control characters never reach a terminal in any layout, except a tab in
  `Layout::Unwrapped`.
- The first failure of a stream is kept for the rest of the process and nothing
  clears it. Do not add a way to go on printing after it.
- Lock order: the lock of the standard stream, then the `Output` of the stream,
  then the settings. A message is formatted before all of them.
- Each exit code has one meaning in all programs. A new meaning gets a new code
  and a row in the README table.
- `logging` creates files with `create_new` and never opens an existing file. A
  log can hold callsigns, positions and messages, so on Unix a file gets the
  mode 0600 and a new directory 0700.
- Unit tests write to buffers. Each program that prints has a process test that
  passes `testing::closed_pipe` as stdout and expects exit code 1 and one error
  from `testing::final_error`. Do not build such a pipe by dropping a reader: a
  process that a parallel test starts can inherit the reader, and the write then
  succeeds.
- A program that saves something when it ends takes its signals from
  `signals::EndSignals`. It has a process test that sends it Ctrl-C and SIGTERM
  with `testing::Program`. No test can start a program that opens a window: one
  test runs the parts that end it and sends itself the signals with
  `testing::raise`. A program for a terminal takes `EndSignals::with_hangup`; a
  service does not, so that `nohup` works.
- A program that looks up names on Tokio uses `runtime::Runtime`. After a signal
  `#[tokio::main]` still waits for a lookup that hangs.
- A program with a clap parser tests its README with `testing::parse_commands`,
  or with `testing::commands` if a feature of the program adds commands.

## Variables

These rules hold for `variables` and for each program that uses it.

- A command reads variables and `.env` only for what its options do not give. A
  mistake in the file does not stop a command that needs nothing from it.
- A variable names one file, never a directory with expected file names in it.
  No command has a default path.
- Put the environment over the file before `$NAME` is worked out.
- Refuse a path with a secret in it, also when it comes through other variables.
- Never show a part of a secret in a message or in the output of a test. The
  text after a `$` in a secret is a part of it. A command that lists the
  variables tells only whether a secret is set.
- Test the `.env.example` of a program in a child process with an empty
  environment.
