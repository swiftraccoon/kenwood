# thd75-tui

Terminal dashboard for the Kenwood TH-D75, using
[`kenwood-thd75`](https://github.com/swiftraccoon/kenwood/tree/main/thd75),
[Ratatui](https://ratatui.rs/) and
[Crossterm](https://github.com/crossterm-rs/crossterm). This package is an
unpublished binary and exports no Rust library API.

## Running

```sh
cargo run -p thd75-tui -- --port /dev/cu.usbmodem123 --baud 115200
```

The baud rate must be nonzero. Omit `--port` to discover one USB serial port;
multiple matches require explicit selection. With no USB port, macOS selects
the paired Bluetooth display name `TH-D75` through the native transport, which
rejects ambiguous names. Other platforms discover one Bluetooth serial port.
On macOS and Linux, `--port 00-11-22-33-44-55` selects an exact Bluetooth
address. Direct Linux RFCOMM uses channel 2. The initial open waits for
kernel confirmation and retries a busy socket once after one second
within a 20-second deadline. The model transport retries a busy socket
on reopen at one-second intervals for up to 30 seconds.
On Linux and Windows, prefix an opaque Bluetooth serial path with
`bluetooth:` (for example `--port bluetooth:COM7`) to force the SPP preset.
Use USB control to switch Bluetooth off.

Initial connection reads the CAT model and serial identity before enabling
auto-information. Reconnect closes the previous connection, searches the
original USB endpoint and available USB paths, and compares the original CAT
serial number and model code before sending state-changing commands.
Serial Bluetooth retains its path and preset. Native Bluetooth reconnect uses
the exact opened address. A failed connection close stops replacement attempts.
Unproved binary links are refused rather than receiving a mode-changing recovery
preamble. `--exit-terminal-mode` offers Menu 650 guidance after the corresponding
link diagnosis; EOF and input errors stop retries.

## Browsing and comparing snapshots

```sh
cargo run -p thd75-tui -- --offline current.bin
cargo run -p thd75-tui -- --offline current.bin --compare saved.d75
cargo run -p thd75-tui -- --port /dev/ttyACM0 --compare saved.bin
```

`--offline FILE` loads a read-only snapshot without opening a radio or
accessing the dashboard cache. Both file options accept raw MCP images
and complete SD card configurations. A `.d75` filename requires the SD
header. Each input read stops after the largest supported file size plus
one byte. Channel names and settings can contain private information.

Press `c` to browse programmed channels and `/` to search by name, number,
receive frequency prefix in MHz or mode. Enter keeps the filter and Esc
clears it. Press `o` to cycle through number, frequency, name and group
order. Press `x` to show channels sharing receive frequency and mode with
another programmed slot. Duplicate detection precedes the text filter.
Use `S` to inspect MCP settings.

`--compare FILE` opens the `m` panel with changes from the displayed
snapshot to the specified backup. Use `j` and `k` to move through regular
channels, group names and menu fields. Menu values longer than eight
stored bytes show the changed field name only. Decode failures appear
in the affected section. The comparison never writes a backup to the radio.
In a connected session, the initial snapshot comes from the cache if
available. Press `r` in the `m` panel for a fresh read. Successful reads
and verified setting changes refresh the comparison. If the comparison
file resolves to the cache path or the paths cannot be distinguished,
updates stay in memory and disk cache writes are disabled.

## Dashboard

Connected sessions open on the live dashboard. Press `h` to return from
another panel. Offline snapshots open in the channel browser and
`--compare` opens the comparison. Viewing the dashboard never enables GPS,
enters a packet mode or requests a transmission.

- The radio panel shows the reported battery level, GPS receiver power,
  GPS PC output and the age of the latest complete CAT poll. GPS power
  and output are independent settings. A current local fix appears when
  the CAT stream supplies valid GGA or RMC data.
- The APRS panel on the dashboard separates the radio's TNC mode and data
  band from the computer's KISS session. In CAT mode the radio can report
  firmware-managed APRS, but individual packets are unavailable there.
  During a KISS session the dashboard counts each decoded AX.25 packet
  once and shows its source and age. The count starts at zero on entry.
  After exit, the last session's activity is marked as previous. Opening
  a new session clears that summary. CAT observations pause during KISS.
- Band panels show live frequency, mode, power, squelch, step and attenuator
  observations. Between commands the radio task listens for CAT updates.
  Each squelch opening permits one S-meter request. A queued close, pushed
  reading or notification gap cancels the pending request. Closing the
  squelch displays S0 without another request. Missing values show
  `Unavailable` or `?`. Relative toggles require a current observation.
- The connection panel counts CAT exchanges, errors, timeouts and missed
  notifications. It shows last and maximum exchange latency and successful
  restorations over reconnect attempts for the current radio handle.
  Replacing the handle after a disconnect updates the endpoint and starts
  fresh counters. The replacement count spans the dashboard session.
  A notification gap clears both bands' monitor observations.
- The memory browser inspects regular channels. Enter recalls a programmed
  slot on the target band. Press `e` to edit the selection or `:` for a
  new operation, including on a radio with empty memories.
- The APRS panel receives decoded events and tracks up to 256 stations and 128
  outgoing delivery records. A configured live radio callsign is required to
  enter APRS mode. Automatic acknowledgements and query responses are off.
  Messages and position reports use a direct path with no requested
  digipeaters. Message IDs initially indicate queueing. Later events
  report delivery, rejection or expiry.
- D-STAR CAT controls prepare CQ, URCALL, reflector-link and unlink fields.
  They do not transmit those commands or open a reflector network connection.
  To check an existing Terminal connection, use `dstar start <callsign>` in
  `thd75-repl`. The dashboard stays in CAT mode for D-STAR controls.
- The MCP panel reads the complete model memory image. Settings are staged
  separately from the displayed snapshot, queued through a bounded command
  channel, and written only after an exact live page comparison. The displayed
  value changes after verified completion. A failed or stale write retains the
  previous image and requires a fresh read. Full-image writes are unavailable.

`Tab` changes focus, `?` shows controls, and Ctrl-C quits. Close a prompt
with Esc before using `q` to quit. Channel and frequency entry retain up
to 4,096 UTF-8 bytes, other prompts up to 1,024. The command queue holds at most 32 pending
operations; a full or closed queue reports rejection. Shutdown discards queued
requests that have not started and finishes the current radio operation.
APRS shutdown attempts KISS exit and, after a successful exit, CAT restoration.
Every result then attempts connection close and joins the radio and keyboard
tasks before restoring the screen.
Operation, connection-release and terminal-restoration failures are reported
independently. Shutdown can wait for the model operation's transport deadline.

## Frequency entry and recovery

Focus a band with `1` or `2`, press `f`, enter MHz and press Enter. Review
the band and target before pressing uppercase `Y`. Esc cancels.

- `145.245` or `145.245 direct` requests a guarded VFO change. The driver
  checks the current band, mode, display, step and permitted interval,
  then verifies the complete record. An unsupported profile is refused.
- `145.245 steps` walks UP/DW with readback after every step. This can
  select a band and leave completed steps in place after an error. It
  creates no rollback record.
- `223.040 dv-mcp` requests the separate Band B DV operation through MCP.
  It requires the driver's checked USB profile and saved mode page.

Press `R` to inspect and restore a direct tune. Recovery uses the same
files as `thd75-repl`. Use `:journals` to inspect both files, `:rollback`
to restore channel or group changes, or `:accept tune` and
`:accept channels` to keep the current settings and permanently discard
the corresponding rollback. Each restore or discard requires a separate
`Y`. Restoring checks the radio identity and live state. A stale state
is refused. Read memory again with `m` then `r` after channel recovery.

Each kind allows one pending change. Resolve it before another change of
that kind. A journal can survive an interrupted write or application exit.
Files are `tune.journal` and `channels.journal` in `$XDG_STATE_HOME/thd75`
or `~/.local/state/thd75` on Unix, and `%LOCALAPPDATA%/thd75` on Windows.
They can contain radio identity, frequencies and private memory data.

## Channel editor

Read the radio with `m` then `r`. Press `:` and enter an operation below,
or use `e` from the channel screen to prefill the selected edit.
Enter builds the complete preview without writing. Scroll with `j`/`k`,
Page Up/Down or Home/End. Only uppercase `Y` submits a change. Esc
discards the preview. The driver compares the guarded pages and verifies
the writes before the dashboard replaces its displayed snapshot.

```text
create 42 band=vhf hz=145240000 name=Club%20West
edit 42 shift=minus offset=600000 signaling=tone tone=100.0
bulk 42,51-54 group=2 lockout=on
copy 42 80
move 80 81
reorder 42=51 51=42
sort frequency 51-54
resolve keep 42 remove 81
delete 51,53-54
groups
group 2=Home
restore saved.bin 42,51-54
group-restore saved.d75 2
```

Slots are 0 through 999. Use individual numbers or ascending ranges
without overlaps. Sort by `frequency`, `name` or `group`. Duplicate
resolution verifies that the named removals match the keeper.
Use `%20` for spaces and `%25` for a literal percent in names, callsigns
and paths. Creation requires `hz` and `band` and starts with simplex FM
and 5 kHz steps. Edits preserve unspecified fields.

| Fields | Values |
| --- | --- |
| `band`, `hz`, `mode` | `vhf`, `uhf`, `220` or `50`, receive hertz, stored mode |
| `name`, `group`, `lockout` | Display name, group number, `on` or `off` |
| `rx-step`, `tx-step`, `fine-step` | Hertz |
| `reverse`, `fine` | `on` or `off` |
| `shift`, `offset` | `simplex`, `plus`, `minus` or `minus7.6`, offset in hertz |
| `tx` | Split transmit frequency in hertz, exclusive with shift and offset |
| `signaling`, `tone`, `ctcss`, `dcs` | `off`, `tone`, `ctcss`, `dcs` or `cross`, tones in hertz, DCS such as `D023` |
| `cross` | `d/o`, `d/c`, `t/c` or `t/d` |
| `ur`, `rpt1`, `rpt2` | D-STAR callsigns |
| `digital`, `code` | `off`, `code` or `call`, digital squelch code |

For a local `RepeaterBook` CSV export up to 8 MiB, `rows list.csv` shows
physical line numbers and `compare list.csv` compares programmed channels.
`import list.csv 2=42 4=81` maps selected lines to empty slots.
`correct list.csv 42=tone 51=input 52=both` changes selected fields of
uniquely matched FM repeaters. Both operations use the same preview.

## GPS, station map and position privacy

Open GPS with `g`. On its main pane `g` toggles the receiver and `p`
toggles PC output. Match the radio's PC output interface to the active
USB or Bluetooth connection and select GGA or RMC. The report counter
includes valid sentences without a position. Zero means no parsed GGA
or RMC has arrived since connection or GPS output reset. The GPS panel shows
position and age, plus satellite count, quality, altitude, speed and
course when supplied. A fix expires ten seconds after receipt.

Press `z` in GPS or APRS to toggle the north-up map. Range and initial
true bearing use a spherical Earth of radius 6,371 km. The origin is
the local fix, clearly marked when historical, or the latest reporting
station if no local position is available. The dashboard keeps up to
64 changed local positions and 256 received station positions in memory.
Press `j` and `k` to select a station. Page Up and Page Down move through
later and earlier history entries respectively.
The map uses no network service. Exit clears this history.

Press `a` to open APRS, then `a` again on its main pane to enter KISS.
CAT fixes pause while KISS is active. Press `b` to inspect a single
public RF position report using the fix captured at KISS entry. Only
uppercase `Y` requests transmission, and both confirmation and actual
dispatch require that same fix to be under ten seconds old. After
expiry, leave KISS to obtain another fix. A successful TNC write does
not confirm RF delivery. Receiving stations can redistribute the report.

## Cache and diagnostics

The cache stores only validated, complete memory images. Reads are bounded to
the model image size plus one growth-detection byte. Replacement writes use an
exclusive temporary file, file sync and rename; containing directories are not
synced. Cache failures are displayed independently of completed radio work.

Cache locations are `~/Library/Caches/thd75-tui/mcp.bin` on macOS,
`$XDG_CACHE_HOME/thd75-tui/mcp.bin` or `~/.cache/thd75-tui/mcp.bin` on Linux,
and `%LOCALAPPDATA%/thd75-tui/mcp.bin` on Windows. If no platform cache directory
is available, disk caching is disabled. Cached data is a snapshot; live writes
still compare the complete page on the connected radio.

Setting `RUST_LOG` enables `thd75-tui.log` in the working directory when that
file can be created. Sessions using `--offline` or `--compare` disable file
logging to protect backup inputs. Logging setup failure leaves the dashboard usable.

Part of the [Kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
