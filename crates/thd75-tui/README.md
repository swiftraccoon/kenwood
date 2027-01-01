# thd75-tui

Shows a Kenwood TH-D75 on the whole screen of a terminal and controls it with
single keys: both bands, memory channels, settings, APRS stations and a map. For
a screen reader, a script or a log take
[`thd75-repl`](https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75-repl).

## Start

Connect the radio to the computer with a USB cable and turn it on. Then, in a
copy of [this repository](https://github.com/swiftraccoon/kenwood) and with
[Rust](https://www.rust-lang.org/tools/install) installed:

```sh
cargo run -p thd75-tui
```

```text
┌ Band A  [f] MHz  [R] Undo ───────────┐┌ Band B  [f] MHz  [R] Undo ───────────┐
│ 144.390 MHz   RX                     ││ 446.100 MHz  Idle                    │
│ SQ2  FM  Pwr:H                       ││ SQ2  DV  Pwr:L                       │
│  S ▓▓▓▓▓░░░░ S5                      ││  S ░░░░░░░░░ S0                      │
│  Step:5.0 kHz ATT: Off               ││  Step:12.5 kHz ATT: Off              │
└──────────────────────────────────────┘└──────────────────────────────────────┘
┌ Radio ───────────────────────────────┐┌ APRS activity ───────────────────────┐
│ Battery    ▓▓▓  Full                 ││ Host KISS  Inactive                  │
│ GPS        On                        ││ Radio TNC  APRS · Band A             │
│ PC output  Off                       ││ Packets RX Unavailable               │
└──────────────────────────────────────┘└──────────────────────────────────────┘
┌ CAT connected · replacements 0 · /dev/cu.usbmodem101 ────────────────────────┐
│ CAT 189  errors 0  timeouts 0  missed 0                                      │
│ last 2ms  max 38ms  restored 0/0                                             │
└──────────────────────────────────────────────────────────────────────────────┘
 [1] Band A  [2] Band B  [Tab] Change focus
 [c] Channels  [s] Settings  [g] GPS  [a] APRS  [m] Memory  [?] Help  [q] Quit
```

`?` explains the page with its keys and words, and `q` ends the program. Band A
is selected at the start: `k` and `j` change its frequency by one step.

| Key | Page |
|---|---|
| `h` | Dashboard: battery, GPS, APRS and the connection |
| `c` | Memory channels |
| `s` | Settings that a command changes |
| `S` | Settings in the memory of the radio |
| `a` | APRS: stations, messages and your position |
| `g` | GPS; `z` opens the map, here and on the APRS page |
| `d` | D-STAR: own callsigns, destinations and DV Gateway |
| `m` | Memory: read it, compare it with a backup |
| `F` | FM radio, which is controlled at the radio |

Opening a page changes nothing on the radio. `c` and `S` need a copy of its
memory: press `m`, then `r`. This takes about a minute over USB and at least
nine over Bluetooth. The next session with this radio begins with this copy.

The program takes the radio on USB, or else the paired one, which it does not
find on Windows. `--port` names another: `/dev/cu.usbmodem101`, `COM5`, on macOS
and Linux the Bluetooth address `00-11-22-33-44-55`, on Windows
`bluetooth:COM6`. After a lost connection it goes on only with the same radio.
`cargo run -p thd75-tui -- --help` explains all options.

## What is written, and when

| Keys | What they change | Undo |
|---|---|---|
| Those of a band, a channel, page `s` and the GPS | The radio, at once | Set the old value |
| Enter, `+` and `-` on page `S` | A setting in the memory, at once | Set the old value |
| `f` on a band, `446.100 steps`, `Y` | Its frequency, step by step | Set the old value |
| `f` on a band, `446.100`, `Y` | Its frequency, at once. Only with firmware `1.03.AZM` | `R` |
| `:` or `e`, an operation, `Y` | Memory channels and names of groups | `:rollback` |

Before a change in the memory the program compares the radio with its copy, and
writes nothing if they differ. Afterwards it reads back what it wrote. If they
differ or a write fails, the copy `may be old`: the program refuses other
changes until you read the memory again, and does not keep this copy for the
next session.

You are responsible for every transmission. The program transmits a message
after `M` and Enter on the APRS page, up to five times until it is acknowledged,
and your position once after `b` and `Y`. Two settings of page `s` let the radio
transmit by itself: `VOX`, when it hears a voice or noise, and a `Beacon Mode`
other than Manual, while its TNC is in APRS mode.

## Change memory channels

Press `:` and enter an operation, such as `edit 42 shift=minus offset=600000` or
`bulk 42,51-54 group=2`. Enter shows what it would change, and `Y` writes it.
The help has all operations, the settings of a channel with their values, and
how to take repeaters from a list of the website `RepeaterBook`.

Before a change that `:rollback` or `R` can undo, the program saves the old
settings in a file, the journal. It refuses the next change of the same kind
until you undo this one, or keep it with `:accept channels` or `:accept tune`.
After an interruption start it again: `:journals` shows what can be undone.

## Look at a backup

```sh
cargo run -p thd75-tui -- --offline old.bin
cargo run -p thd75-tui -- --offline old.bin --compare new.d75
cargo run -p thd75-tui -- --compare old.bin
```

The first shows the channels and settings of a backup without a radio, the
second what differs between two backups, and the third what differs between the
radio and a backup. The files are only read. To save a backup, take
`channel snapshot now.bin` in `thd75-repl` or Menu 800 of the radio.

## Files

| File | Purpose | Place | Private data in it |
|---|---|---|---|
| `mcp.bin` | The copy of the memory, for this program only | `~/Library/Caches/thd75-tui` on macOS, `thd75-tui` in `$XDG_CACHE_HOME` or `~/.cache` on Linux, `%LOCALAPPDATA%\thd75-tui` on Windows | Serial number, callsigns, messages, positions, all settings |
| `channels.journal`, `tune.journal` | The old settings until you undo or accept a change, also for `thd75-repl` | `thd75` in the state directory | Serial number, parts of the memory |
| `thd75-tui.log.` and the start time | The log of a session with `RUST_LOG=debug` in the environment | `~/Library/Logs/thd75-tui` on macOS, `thd75-tui` in the state directory on Linux, `%LOCALAPPDATA%\thd75-tui\logs` on Windows | Callsigns, messages, positions |

The state directory is `$XDG_STATE_HOME` or `~/.local/state`, on Windows
`%LOCALAPPDATA%`. On macOS and Linux only you can read these files. The program
sends them nowhere and never removes a log.

## Limits

- The terminal needs 80 columns and 24 lines.
- Changes in the memory work with firmware 1.03 of Kenwood and with the patched
  firmware `1.03.AZM`.
- If you close the terminal or end the program with `kill`, it finishes what the
  radio is doing, as after `q`. Only the reading of the memory ends early.
  Windows leaves the program only a few seconds for that.
- An error is printed after the screen is closed. The exit code is 0 after `q`,
  1 after a failure, 2 for a wrong command line, and 129, 130 or 143 after the
  signals `SIGHUP`, `SIGINT` and `SIGTERM`.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
