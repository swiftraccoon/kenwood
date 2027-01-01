# thd75-tui

## Pages and help

- The help page of the program, `src/help_text.rs`, is the reference of its
  pages, keys and operations: a new one gets a line there. `--help` explains the
  options. Tests compare the help page with the program.
- `kenwood-thd75` reads the words of the channel editor, and `thd75-repl` takes
  the same: `ChannelOperation` an operation, `ChannelFields` its `key=value`
  settings. A new operation or key goes there, then into the examples of the
  prompt in `src/ui/review.rs`, and an operation into the help page, too. Tests
  compare both with `ChannelOperation::EXAMPLES` and `ChannelKey::ALL`.
- The README shows the dashboard. After a change of that page the failed test
  prints the new picture.
- The D-STAR page only shows: no CAT command sets a destination. It names the
  commands of `thd75-repl` that change a callsign or check the modem of Terminal
  Mode. Opening it must never queue Terminal entry or a write.

## Values

- A value that the radio has not told is `None` and shows as `Unavailable` or
  `?`. A change by one step refuses to work without the present value: never
  take Off, zero or the first value instead. Never call the FM radio off when
  its state is unknown.
- Take the values of a setting from `ALL`, `MIN`, `MAX` and the checked
  constructors of the library. A stored value that the library does not know
  stays visible or is an error, and never becomes a value of the menu.
- Never poll `SM` or `BY`. `StateMonitor` takes in the `BY` that the radio sends
  by itself, and `SM` is read only after its `BecameBusy`. On a new stream both
  values are unknown.

## Connection

- One task has the radio and one thread reads the keyboard. `q`, Ctrl-C, a
  signal and a failure of the screen all end in `session::run`. It waits for the
  radio task, shows what the task still does, and gives up only when it has
  heard nothing of it for a minute, or for ten in programming mode.
- At the end a reading of the memory stops after its page, through `McpStop`.
  A write always goes on to its end.
- The program takes SIGHUP, SIGINT and SIGTERM itself. Otherwise a signal leaves
  the terminal in raw mode and the radio in KISS or programming mode.
- `crossterm` reads a closed terminal for ever, with a whole processor. So
  `src/keyboard.rs` looks at the terminal before each `event::poll`.
- At the end stop APRS, keep the `Radio` that comes back even after a failure,
  try to bring the commands back, turn auto-information off, and see the
  connection closed before the runtime is dropped. What fails is printed after
  the screen is closed, with what to do at the radio.
- Keep the serial number and the model code of the radio while its USB port
  disappears and comes back. Close the old connection before the search opens
  another port, and send a candidate only `ID` and `AE` until it is known to be
  the same radio.
- Never end KISS mode on a radio that was found again and is not known to be the
  same.
- A native Bluetooth connection keeps the address that was opened.
- A connection that cannot be closed ends the search.

## Changes

- Change a setting of the memory in a copy. The radio compares the whole page
  with the expected one before it writes, and the image on the screen changes
  only after the check. When the result of a write is not certain, or the radio
  has other bytes than expected, keep the old image on the screen, refuse
  changes until the memory was read again, and remove the stored copy, so that
  the next session does not begin with it. An error from before the comparison
  says nothing about the copy.
- The stored copy has the serial number of its radio. Never show the copy of
  another radio, or a file that does not name one.
- Never add a command that writes a whole image or single bytes without this
  comparison.
- Change a frequency by checked `UP` and `DW` steps, or with the functions of
  the library for direct tuning, which check the settings of the band and keep a
  journal. Auto-information is off meanwhile. Turning it on again is a step with
  a result of its own, and the monitor then starts anew.
- Never undo or accept another journal than the one in the preview.

## APRS

- The program is a station of `aprs-station`, and the radio is its modem. What
  the radio sends never ends APRS, also when it cannot be read: a message tells
  it.
- The position from before the start of APRS never goes to the automatic
  answers. Its age, callsign and band are checked again before the one report
  that was confirmed.
- Automatic acknowledgements and answers to questions stay off, and the packets
  ask for no digipeater. They name `APK005` as the program, the name of the
  TH-D75.
- Never say that a message was sent while it waits.

## Output and tests

- Print only before the screen opens and after the terminal is restored, with
  `aprintln!` and `aeprintln!` of `cli-console`; `src/main.rs` denies the print
  lints. Events go to a log file and never to standard error, which is the
  terminal of the screen.
- Tests use a scripted radio, a terminal in memory, a keyboard that they supply
  and temporary directories. Only `tests/terminal` starts the whole program,
  with `--offline` and in a pseudo-terminal of its own. No test may use the
  terminal in which it runs, a Bluetooth connection or a radio.
