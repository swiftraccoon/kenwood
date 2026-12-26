# thd75-tui

## Pages and help

- The help page of the program, `src/help_text.rs`, is the reference of its
  pages, keys and operations: a new one gets a line there. `--help` explains the
  options. Tests compare the help page with the program.
- `kenwood-thd75` parses the words of the channel editor: `ChannelFields` the
  `key=value` settings, `RegularChannel::parse_selection` the lists of channels.
  A new key goes there, then into the examples of the prompt in
  `src/ui/review.rs`. The help page takes it from `ChannelKey::ALL`, and a test
  looks for it in both.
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

- One task has the radio and one thread reads the keyboard. Every ordinary exit
  waits for both.
- At the end stop APRS, keep the `Radio` that comes back even after a failure,
  try to bring the commands back, and see the connection closed before the
  runtime is dropped.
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
  only after the check. When the result of a write is not certain, keep the old
  image and refuse changes until the memory was read again.
- Never add a command that writes a whole image or single bytes without this
  comparison.
- Change a frequency by checked `UP` and `DW` steps, or with the functions of
  the library for direct tuning, which check the settings of the band and keep a
  journal. Auto-information is off meanwhile. Turning it on again is a step with
  a result of its own, and the monitor then starts anew.
- Never undo or accept another journal than the one in the preview.

## APRS

- The program is a station of `aprs-station`, and the radio is its modem. What
  the radio sends never ends APRS, also when it cannot be read: the last line
  tells it.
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
  and temporary directories. No test may open a terminal, a Bluetooth connection
  or a radio.
