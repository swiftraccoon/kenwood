# tmd750-repl

## Commands and help

- The help is the reference of the commands. A new command at the prompt gets a
  line of at most 69 characters in `src/help.rs`, and `parse_command` or
  `src/cat.rs` its words.
- The help of an `mcp` command is the doc comment of its request struct. A
  comment on the variant in `McpCommand` would take its place.
- A new `mcp` command that needs no radio returns `Some` in `run_offline` and
  `Ok(())` in `validate_endpoint_selection`. One that needs a radio returns
  `None` and requires `--port`.
- A new `apply` or `set` command has `after_help = WRITE_HELP`, takes the texts
  of `--backup`, `--apply` and `--output` from its neighbors, and
  `next_line_help` on its option struct.
- Every command names a profile with `--profile` and `kenwood_tmd750::Profile`,
  and prints it as that type does. Where it can be left out,
  `mcp::profile::or_in_use` takes the one in use. Reports write its number in
  the field `slot`.
- `mcp settings` takes every name, value, limit and effect from
  `kenwood_tmd750::settings`, never from a table here. `command_of` only maps a
  menu that holds no settings to this program's command for it.
- Commands in fenced blocks of `README.md` are parsed by a test. Commands in its
  tables are not.

## Output and sessions

- Every message is printed with `aprintln!`, and every warning and error with
  `aeprintln!`, of `cli-console` in `Layout::Wrapped`; `src/main.rs` denies the
  print lints. Only the prompt goes to stdout directly.
- A session calls `cli_console::check` before each command: it ends, and closes
  the connection, when its output can no longer be written.
- `Request::parse` reads the command line before anything is opened. A wrong one
  ends the program with exit code 2, a refusal with 1.
- `execute_command` takes the connection and gives it back, because `watch`
  hands it to the library's `LiveStatus`.
- Ctrl-C ends a running `watch` and not the session: a session that takes
  commands waits for `watch::session_interrupt`, never for
  `tokio::signal::ctrl_c`.
- What uses programming mode or transmits waits for `end_signal::received`, so
  that a terminal window that is closed ends it like Ctrl-C. Otherwise that
  kills the program, and the radio stays in programming mode or goes on
  transmitting.
- Every write and every action except `rx` goes through
  `CommandPolicy::admit_mode_write`, which over native Bluetooth needs a fresh
  Gateway Off reply. Never put a condition in front of `rx`: it stops a
  transmission.
- `tx` transmits only through `Radio::transmit_until`, with a time of at most
  `MAX_TRANSMIT_HOLD` that Ctrl-C cuts short. Never add a transmission without
  an end. The library sends `RX` itself after an unconfirmed `TX`, so "send rx"
  is the next action exactly on `Error::ReleaseUnconfirmed`.

## What may reach the radio

- Every `apply` and `set` reaches the radio only with `--apply` and `--port`.
  For `mcp settings apply` alone, `--bluetooth` or `--bluetooth-address` can
  replace `--port`, with a native backup of that radio.
- `mcp reentry-probe` requires `--port` and `--approve-live-test`.
- `mcp wlan` is one call of `TmD750`. It needs `--port` but no `--apply`,
  because the user asks for nothing else. It makes no backup and no other file,
  because a radio with WLAN on is sure to answer only for the first seconds.
- `mcp card-backup` is one call of `TmD750`, too. It needs `--port`, only reads,
  and leaves nothing but the file of `--out`.
- `dstar start` and `dstar probe` turn Terminal Mode on and put the settings
  back. They need no `--apply`, because the user asks for nothing else, and they
  change nothing before a USB port for the modem is there besides the connection
  of the commands, and the reflector is linked.
- Do not add a command that reaches the radio outside these conditions.
- Native Bluetooth takes `mcp probe`, `mcp backup` without `--position-memory`
  and `--startup-pictures`, and `mcp settings apply`. The program refuses every
  other `mcp` command before it starts the helper.
- A write over native Bluetooth checks its options, its backup and its value
  before it looks for a radio, and refuses one whose address is not that of the
  backup.
- A new write of the library is tried on a radio with a command of this program,
  such as `mcp channels apply`, never with a driver of its own, so that every
  run leaves a journal, transcripts and a report.
- No test may open a port or a Bluetooth connection.

## Writes

- A write of an `mcp` command except `mcp wlan` reaches the radio only through
  `mcp::link::WriteLink` (`UsbLink` or `NativeLink`): open, the DV Gateway Mode
  in which it writes, hold after the exit, check afterwards. Never branch on the
  connection inside a workflow.
- Every `apply` and `set` hands a `PagePlan` to `mcp::page_apply`. A new one
  adds a `PlanKind` with its words, never a workflow of its own.
- With WLAN on, the operation panel can crash in programming mode. `TmD750` sees
  to that itself. Every other workflow that writes, or reads more than a few
  pages, asks `McpSession::profile_with_wlan_on` right after the entry, and ends
  the session when WLAN is on. Only a backup without start-up pictures at the
  port of the main unit does not ask. The refusal comes from
  `mcp::wlan::refusal`.
- The check after a write wants the DV Gateway Mode from before. A change with
  which the radio reports another one, or takes no more commands at the port in
  use, says so with `PagePlan::with_afterwards`.
- `mcp settings apply` hands over `Plan::guarded_replacements`, never
  `replacements`. The equal pages in it stop the run when something that the
  plan relied on has changed since the backup.
- The journal and the progress of a session are callbacks that return futures.
  What can block in them, such as a sync of a file or a print, runs through
  `capture::BackgroundSync` or `mcp::print_in_background`: the radio gives up
  programming mode after a second without a request, and the library keeps the
  session alive only while it awaits the callback.
- The library drops the future of a callback when the connection fails or the
  radio falls silent, and a thread that it waited for goes on. What such a
  thread returns has to be asked for after the session, as
  `BackgroundSync::finish` does.
- Before programming mode over USB, `other_ports::settle_and_hold` waits until
  the port of the operation panel has been there for `SETTLE_QUIET`. That port
  goes away once more after it first answers `ID`, and a command at that moment
  fails with `ENXIO`. Open the port that the wait returns, because Linux can
  give it another path.
- Every session over USB holds the other USB port of the radio, from before it
  opens its own until that one is closed: a command of another program there
  would end programming mode halfway. When the connection fails,
  `OtherPorts::end_if_lost` ends programming mode at the held port, and comes
  before the close, because the radio waits for a second only. Calls of `TmD750`
  do all this themselves.
- Enter programming mode only with a call that asks whether to stop, such as
  `Radio::enter_mcp_unless`: it can wait ten seconds for the end of a
  transmission, and Ctrl-C has to end that. After an error,
  `Radio::may_be_in_programming_mode` decides about `RecoveryRequired`.
- After programming mode over USB, the radio is checked with
  `reconnect::verify_readiness`, never with a single `ID`: the port of the panel
  is back within seconds and answers `ID` only later.
- It runs the library's `radio::readiness` through `mcp::reconnect::host`, which
  only writes each list of ports, wait and open to the transcript. Never add a
  loop, a retry or a time limit here.
- Limits and times that come from the radio are imported from the library, never
  copied: the constants of `radio::readiness`, and `select_pinned` of
  `transport::reenumeration`.
- `Radio::new` gives the first reply over Bluetooth ten seconds and every later
  one five, when the connection says `uses_bluetooth`. So a type that wraps a
  connection passes on `uses_bluetooth` and `uses_usb_serial`.
- The first reply after programming mode gets
  `bluetooth_first_reply_timeout_after_exit`, counted from the moment the
  exiting read returned, never from the new open.
- Never give USB the time for the first reply over Bluetooth, and never set a
  time for the connections of `radio::readiness`: its repeated `ID` depends on
  the 1.5 seconds that it sets itself.

## D-STAR modem

- `dstar` runs from the command line only: it needs two connections to the radio
  and the keyboard for itself.
- `dstar::session` makes the radio a modem with `TmD750::run_terminal` alone,
  over Bluetooth, too: never through `native`. That call puts the settings back
  on every way out of a run, and no signal ends it.
- `DstarStation` of `dstar-station` has the link and the modem, and decides
  where each part of a call goes. This program prints its events, and changes
  the link as they and the typed lines ask for it. A new rule for calls goes
  there.
- Every line of a run goes through `Printer`, whose thread prints it: neither
  the modem nor a call may wait for the terminal.
- A test of the command line names a port that cannot exist, so that it reaches
  no radio.
- No dependency on `kenwood-thd75`, directly or through another package.

## Reports and files

- A capture directory is always a new one, with mode 0700 and files of mode
  0600; an existing path is refused. The parent of `--output` must exist.
- A file that grows during the session comes from `capture::Recorder::create`,
  before the radio is opened. The report comes from `capture::save_report`,
  whole and last.
- The words in a report are a contract with other programs and do not follow the
  names of the library. Write them with an exhaustive `match`, as
  `src/report_labels.rs` does, never with a `Display` of the library.
- A word or a field that gets another name or meaning raises the
  `format_version` of its report. A new one does not. Both go into
  `REPORTS.md`. The program reads the present format only.
- `mcp::snapshot` takes a backup by its pages, its transcripts and the last
  answer of the radio. Never let it check the lists of ports, the waits or the
  attempts in a report: the library decides about them and changes them.

## Tests

- A test of a backup or a write has `#[tokio::test(start_paused = true)]`. With
  the real clock, a file that takes 300 ms to save, or a line to print, lets the
  library ask the radio for a sign of life, which no script expects.
- Backups for tests come from `snapshot::tests::fixture()`, which has only what
  the loader reads. Change the `data` of a page in place: the loader refuses a
  missing, an additional or a moved segment.
- A write needs byte 2 of the segment at address 8 to be zero, the byte of the
  memory format.
- Every page of the fixture is filled with `0x42`. Set each byte that a decoder
  checks, such as a bool field or zero padding, or the backup does not load.
- Write a changed fixture with `snapshot::tests::write_new` and a report with
  `capture::save_report`, never with `serde_json::to_writer` on a `File`: that
  makes system calls for every byte of a backup.
