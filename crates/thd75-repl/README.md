# thd75-repl

Controls a Kenwood TH-D75 from a terminal: frequencies, modes and other
settings, memory channels, backups and APRS. Its output is lines of plain text,
for a screen reader, a script or a log.

## Start

Connect the radio to the computer with a USB cable and turn it on. Then, in a
copy of [this repository](https://github.com/swiftraccoon/kenwood) and with
[Rust](https://www.rust-lang.org/tools/install) installed:

```sh
cargo run -p thd75-repl -- status
```

```text
Connected to TH-D75 firmware 1.03 on /dev/cu.usbmodem101.
Reading radio status, please wait.
Radio model: TH-D75
...
Band B frequency: 446.0 megahertz
Band B mode: DV
Band B power: low, half watt
Band B squelch level: 2
Band B attenuator: off
Band B S-meter: S9
Status read complete.
```

The program runs one command and ends. Without a command, as
`cargo run -p thd75-repl`, it starts a session: it asks for commands until
`quit`. Change something, see what happens on the radio, or save a backup with
`channel snapshot now.bin`:

```text
d75> tune b 446.100
Tuned band B to 446.1 megahertz.
d75> mode b fm
Band B mode set to FM
d75> monitor 30
Monitoring CAT updates. Press Ctrl-C to stop.
Band B: busy
Band B S-meter: S5
CAT monitor stopped. Auto-information is as it was before.
d75> quit
Goodbye.
```

`cargo build --release -p thd75-repl` makes the program
`target/release/thd75-repl`, which runs without `cargo`; the rest of this page
writes `thd75-repl` for it. The help of the program has all commands and
options, and needs no radio:

| Command | What it explains |
|---|---|
| `thd75-repl help` | The commands at the prompt |
| `thd75-repl help tune` | One command, here `tune` |
| `thd75-repl --help` | The options, such as the port and the log |
| `thd75-repl backup --help` | The commands for backups |

## Connect

| System | USB | Bluetooth |
|---|---|---|
| macOS | Found, or `--port /dev/cu.usbmodem101` | Found, or `--port 00-11-22-33-44-55` |
| Linux | Found, or `--port /dev/ttyACM0` | `--port 00-11-22-33-44-55`, or found as `/dev/rfcomm0` |
| Windows | Found, or `--port COM5` | `--port COM6 --port-interface bluetooth` |

- Options come before the command: `thd75-repl --port COM5 status`. Without
  `--port` the program takes the radio on USB, or else the paired one, on macOS
  by its name `TH-D75`. When it finds several, it ends. After a lost connection
  it goes on only with the same radio.
- Pair the radio first: turn on Bluetooth (Menu 930), choose Menu 934, start the
  pairing at the computer while the radio counts down, and compare the passkey.
- `thd75-repl --diagnose` shows which radio answers and changes nothing. When
  none does, see whether another program uses the port, and whether the radio
  waits for a firmware update: its USB port then looks the same.
- While DV Gateway (Menu 650) is on, the connection that Menu 985 selects is a
  D-STAR modem, which `thd75-repl dstar start N0CALL` checks, and takes no
  commands. Set the menu to Off at the radio, or by the other connection with
  `thd75-repl --set-gateway-off`.

## Commands at the prompt

A command alone shows a value; with a value it changes it. Without `a` or `b` it
means band A, but a new value needs the band. The arrow keys bring back earlier
lines of the session, which are not saved.

These commands also work alone, as `thd75-repl tune b 446.100`. Only those that
need another one, such as `channel apply` and what follows `aprs start`, belong
to a session.

| To | Commands, for example |
|---|---|
| Tune | `tune b 446.100`, `up b`, `down b`, `step b 5`, `mode b dv` |
| Adjust a band | `squelch b 3`, `power b low`, `att b on` |
| Choose what is shown and used | `band b`, `dualband off` |
| Use memory channels | `channels 0 100`, `ch 5`, `recall b 5` |
| Set your D-STAR callsigns | `callsign 1 N0CALL D75A`, `slot 1` |
| Follow the radio | `monitor`, `meter b`, `health watch 5` |
| Use the GPS | `gps on on`, `gps fix` |

- `tune` goes to a frequency step by step, so it must be a whole number of steps
  away. With firmware `1.03.AZM`, `tune b 446.100 direct` goes there at once.
- `urcall` shows the D-STAR destination, which no command can set.
  `help urcall` tells how to call a station or link a reflector.

### Commands that can transmit

You are responsible for every transmission.

| Command | What it does | Asks first |
|---|---|---|
| `aprs start` | Turns the radio into a packet modem. While `monitor` or `igate` runs, the program acknowledges messages by itself and, with `digi`, relays packets | Yes |
| `position`, `msg` and others in APRS mode | Send a packet | Yes |
| `igate` in APRS mode | Transmits messages from the Internet | Yes |
| `beaconmode ptt`, `auto`, `smart` | Lets the radio send beacons by itself while `tnc` is `aprs` | Yes |
| `tnc aprs` | Lets the radio receive and send APRS by itself. Set `beaconmode manual` first | No |
| `tnc kiss` | Makes the radio a packet modem for another program, which is connected over the interface of Menu 983 and transmits what it wants. `tnc off` ends it | No |
| `vox on` | Lets voice or noise start a transmission | No |

`confirm off` or the option `--yes` turns the question off.

## Change memory channels

```text
d75> channel snapshot now.bin
d75> channel edit 42 name=HOME lockout=on
d75> channel apply
d75> channel rollback
```

- `snapshot` saves the memory of the radio to a new file. This takes about a
  minute over USB and at least nine over Bluetooth. Ctrl-C ends it early,
  together with the program, and leaves no file.
- `edit`, `create`, `copy`, `move`, `sort`, `bulk`, `delete` and `group` show
  what they would change. `apply` writes it to the radio and reads it back.
- `rollback` undoes the change, `channel accept` keeps it. One of them must come
  before the next `apply`.
- `apply` first compares what it will overwrite with the backup, and writes
  nothing when it differs. After a change at the radio make a new snapshot.
- `help channel` has all of these commands, `help fields` the settings of a
  channel with their values. `help repeaterbook` tells how to take channels from
  a list of the website `RepeaterBook`.

## Backups

A backup is a `.bin` file of `channel snapshot`, or a `.d75` file that the radio
writes to its microSD card with Menu 800 and that the official program MCP-D75
uses. These commands need no radio and change no file:

```sh
# What differs between two backups:
thd75-repl backup diff old.bin new.bin
# The backups of a directory, with channel 42 in each:
thd75-repl backup history backups --channel 42
# Find channels:
thd75-repl backup channels radio.d75 --name park --sort frequency
# Try a channel command:
thd75-repl backup plan now.bin edit 42 name=HOME lockout=on
```

To go back to channels of an old backup, enter `channel snapshot now.bin`,
`channel restore old.bin 42 43` and `channel apply`. The program cannot write a
complete backup to the radio. Menu 810 takes a `.d75` file from the card.

## Profiles

A profile keeps up to 16 settings of the display, the sounds and the units.
There are four: `home`, `mobile`, `travel` and `emergency`. After
`profile save home` has read the settings from the radio, `profile preview home`
shows later what differs, and `profile apply home` right after it writes the
saved settings back. `help profile` has the other commands.

## APRS

```text
d75> aprs start N0CALL b 7
aprs> position 40.50 -60.25 Portable
aprs> msg W1AW Hello there
aprs> monitor
aprs> aprs stop
```

This program is now the station N0CALL-7, and the radio its modem on band B,
which must be on the APRS frequency. Menu 983 has to name the connection of the
program, USB or Bluetooth. `monitor` prints what is received, and sends a
message up to five times until it is acknowledged. `igate` passes packets
between the radio and the servers of APRS-IS. For APRS by the radio itself take
`tnc aprs b`, also after `aprs stop`, which leaves it off.

## After an interrupted change

Before `channel apply`, `profile apply` and `tune` with `direct` or `dv-mcp`
write to the radio, the program saves the old settings in a file, the journal.
Nothing is undone by itself. Start the program again and enter
`channel journal`, `profile journal` or `tune journal`: it shows the change,
which you then undo or accept. `help recovery` has all steps.

## Scripts

```sh
# Two commands, the second only if the radio took the first:
thd75-repl tune b 446.100 && thd75-repl mode b fm
# All commands of a file over one connection:
thd75-repl --script commands.txt
```

The file has one command in each line; empty lines and lines that start with `#`
are skipped. `--script -` reads the standard input. The session goes on after a
wrong command and after one that the radio refuses, and ends at `quit` or with
the file. Commands that ask before they transmit need the option `--yes`,
because nobody can answer. What ends the program is on standard error.

| Exit code | Meaning |
|---|---|
| 0 | The command succeeded, or the session came to its end, even when some of its commands failed |
| 1 | The command failed, or the connection, the input or the output of the session |
| 2 | The command line is wrong; no radio and no file was opened |
| 129, 130, 143 | Ended by a hangup, by Ctrl-C or by a termination signal |

A signal ends the program only when a change in the memory of the radio is
complete and the radio has left APRS mode. It ends a backup early. Ctrl-C at the
prompt is like `quit`, and during `monitor`, `health watch` or `igate` it ends
only these.

## Screen readers

- Every line stands for itself and has at most 80 plain characters. A longer one
  goes on in lines that begin with `Continued: `.
- Errors begin with `Error: ` and warnings with `Warning: `. States and units
  are words, such as `on` and `megahertz`. There are no colors and no moving
  cursor.
- `last 5` prints the latest five lines again. `verbose off` prints less while
  the radio is followed, and `--timestamps` puts the time before every line.

`thd75-repl check` tests samples of the output against these rules.

## Files

| File | Purpose | Place | Private data in it |
|---|---|---|---|
| `now.bin` | A backup | Where you say | Callsigns, messages, positions, all settings |
| `channels.journal`, `tune.journal` | The old settings until you undo or accept a change | `thd75` in the state directory | Serial number, parts of the memory |
| `home.profile` | A profile | `thd75/profiles` in the state directory | No |
| `pending.journal` | The old settings after `profile apply` | `thd75/profiles` in the state directory | Serial number, parts of the memory |
| `thd75-repl.log.` and the start time | The log of a session with `--trace` or `--log-level` | `~/Library/Logs/thd75-repl` on macOS, `thd75-repl` in the state directory on Linux, `%LOCALAPPDATA%\thd75-repl\logs` on Windows | Callsigns, messages, positions |

The state directory is `$XDG_STATE_HOME` or `~/.local/state`, on Windows
`%LOCALAPPDATA%`. The program `thd75-tui` uses the same journals. On macOS and
Linux only you can read the files. The program sends them nowhere, and never
overwrites or removes a backup or a log. `RUST_LOG=debug` in the environment
prints events on standard error, without a file.

## Limits

- `channel snapshot` and what writes to the memory, such as `channel apply`,
  `profile apply` and `fm on`, work with firmware 1.03 of Kenwood and with the
  patched firmware `1.03.AZM`.
- `tune` with `direct` or `dv-mcp` and `bt pairing` need `1.03.AZM`. The latter
  was not tried on a radio.
- For the settings of the menu that have no command here, use the radio, the
  program `thd75-tui` or the library
  [`kenwood-thd75`](https://swiftraccoon.github.io/kenwood/kenwood_thd75/).
