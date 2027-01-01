# thd75-repl

## Commands and help

- The help is the reference of the commands. A new command at the prompt gets a
  line in the list of its mode in `src/help_text.rs` and a text in `topic`, with
  lines of at most 69 characters. Tests compare the lists with the texts and
  with the program.
- `kenwood-thd75` reads the words of the channel editor, and `thd75-tui` takes
  the same: `ChannelOperation` an operation, `ChannelFields` its `key=value`
  settings. A new operation or key goes there, then into the help. Tests compare
  the help with `ChannelOperation::EXAMPLES` and `ChannelKey::ALL`.
- A band that is left out can mean band A. A wrong band, switch or number is
  refused before anything is read or written.
- `src/command.rs` reads the words of a command, those of the command line as
  those at the prompt, without a radio. Only the commands of APRS mode have
  their words in `src/aprs_args.rs`.
- `Cli::validate` reads the command and checks what the option parser cannot,
  before anything is opened. A mistake that it finds ends the program with exit
  code 2.
- `Command::parse_alone` refuses what works only in a session: a command that
  prepares others, or that needs what an earlier one did.
- `urcall` only shows the destination of each band: no CAT command sets it.
  `DC` stores own callsigns (Menu 610), never a destination or a repeater.
- `lock` sends nothing: no command for the key lock is known, and `LC` sets the
  light of the display.
- The package has no library. The README is the front page of the program in the
  published documentation. Tests parse the commands in its fenced blocks, and
  run its first command and its first session with the scripted radios `status`
  and `session`.

## Output

- Every message is printed with `aprintln!` of `cli-console` in `Layout::Ascii`:
  lines of at most 80 printable ASCII characters, with everything else escaped.
  `last` uses `replay`.
- `src/main.rs` denies the print lints, and `tests/static_rules.rs` refuses a
  direct write to a standard stream.
- A line has one fact, as a sentence or as `Label: value`. An error begins with
  `Error: `, a warning with `Warning: `. States and units are words. There is no
  color and no moving cursor.
- Text about the radio stays in this program; `src/output.rs` holds the messages
  about checked values. A new message there needs a sample in `src/check.rs`.
- `check` tests eight rules on these samples and names six others that need
  tests of their own. Never call it a certificate of accessibility, or a test of
  everything that can be printed.
- `src/verbosity.rs` is asked where a recurring detail is printed. Errors and
  questions are printed in any case.
- `--log-level` and `--trace` are the options of `cli-console`. A log can lack
  events, so nothing may rely on it.

## Sessions

- The command loop calls `cli_console::check` before each command, and the
  monitors after each event. A session whose output failed closes the connection
  and ends with exit code 1.
- `quit` and the end of the input do the same: they leave APRS mode and close
  the connection. When an operation and the cleanup after it both fail, report
  both. `Goodbye.` is not printed after a failed close.
- `CommandError` says whether the next command of a session can follow. A
  failure of the only command of a command line ends the program with 1.
- `src/signals.rs` takes all signals. One ends the program at once, unless an
  operation holds a `CriticalSignalGuard`. What uses programming mode, or
  changes what the connection carries, holds one until the radio takes commands
  again. `tests/signals` sends a signal to each of these commands. Only the
  reading of a backup ends early, after its page and through `McpStop`. A write
  always goes on to its end.
- While the prompt waits for a key, the terminal has no echo. So the prompt
  holds a guard, too, and `Prompt` puts the terminal back when a signal ends the
  wait. `tests/terminal` compares the terminal before and after the program.
- The first signal that a radio operation took decides the exit code, whatever
  the operation returned.
- Ask with `confirm::tx_confirm` before a command that transmits, and before
  `aprs start`: its monitor acknowledges messages by itself and can relay
  packets. In a script the question is a refusal that reads nothing, so the next
  line stays a command. Keep a refusal, the end of the input and a failure
  apart.

## Connection and modes

- Only the start of a session may look for a port. Later connections go to the
  same `Radio`; never search again when a mode begins or ends.
- A session reads the serial number (`AE`) before its first command. Keep it
  with the `Radio` through every mode, and compare it again before commands go
  on after a repair and before auto-information is set back.
- `--diagnose` sends only `ID`, `FV`, `AE`, `BT` and `TN`. Never add what ends a
  packet mode, or a question to a D-STAR modem.
- `Radio::connect_with_tnc_exit` and `prepare_cat_or_retain_for_diagnosis` ask
  for the model first. Without an answer they end KISS mode, so never use them
  only to look at a radio.
- On macOS `--port` takes the address of a paired radio for Bluetooth, never its
  name or a `/dev/cu.*` path: these do not say which radio it is.
- `--port-interface` needs `--port` with the name of a port. Refuse it, before
  anything is opened, when the name or the system says otherwise.
- `bt off` and `bt pairing` need USB. The user compares the passkey and answers
  at the radio and at the computer, never the program.
- In APRS mode the program is a station of `aprs-station`, and the radio is its
  modem. A frame, a packet or a line of a server that cannot be read is printed,
  and never ends `monitor` or `igate`. The packets name `APK005` as the program,
  the name of the TH-D75.
- `aprs stop` brings the commands back. It leaves the TNC off, and names the
  command for a radio that did APRS by itself before. Never turn that on by
  itself: the radio could transmit.
- Closing the connection to a D-STAR modem leaves Menu 650 as it is.
- A radio that answers as a D-STAR modem gets no CAT command on that connection.
- `dstar start` checks a modem that is there already. It checks the callsign and
  refuses a reflector before it looks for a radio, never tries to end a packet
  mode, leaves the echo off, asks for the status, stops the modem and
  keeps the connection. Never let it turn on DV Gateway mode, change Menu 985 or
  transmit.
- `--exit-terminal-mode` waits until the user has set Menu 650 to Off. It closes
  the connection when the input ends or fails. Otherwise it opens the same port
  again, and checks model and firmware before the first command.
- `--set-gateway-off` works on the connection that takes commands. It checks
  model and firmware before programming mode, and finishes a write that has
  begun when a signal arrives. Report the signal, a failed write and a failed
  close together.

## Programming mode

- Once `0M PROGRAM` is acknowledged, only reads and writes of pages, `ACK` and
  the exit go to the connection.
- When it is not certain that the radio has left programming mode, send nothing
  more, and keep the result that asks for a power cycle.
- The service commands `0G`, `0E`, `9R`, `9E` and `2V` stay out. Add one only
  after its entry, lengths, direction and exit were checked independently.

## Tests

- Tests with a scripted radio need the feature `testing`, by name:
  `cargo nextest run -p thd75-repl --features testing --all-targets`. Never use
  `--all-features` here: no test may reach a radio.
- The scripts in `scripts/aprs-validation` control a radio, and most of them
  transmit on 144.390 MHz as soon as they start. No test runs them, so read them
  after a change of a command or message that they use.
