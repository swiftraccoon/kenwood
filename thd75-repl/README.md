# thd75-repl

Line-oriented CAT control and APRS KISS commands for the Kenwood TH-D75,
with checked command parsing and plain-text output. The library supplies pure
argument, script, formatting and lint operations; the binary owns connections
and mode transitions. APIs are experimental and the package is unpublished.

## Connections and modes

```text
thd75-repl --port /dev/cu.usbmodem1234 --baud 115200
thd75-repl --port 00-11-22-33-44-55 --port-interface bluetooth
```

Initial discovery prefers USB, then Bluetooth. Multiple distinct serial
matches require an explicit selection. An explicit `--port-interface`
disambiguates an opaque serial path. Baud rates are nonzero; serial Bluetooth
uses the model library's preset. Native macOS Bluetooth requires an exact
paired address so reconnecting retains the selected physical radio.

On Linux, an exact address such as `--port 00-11-22-33-44-55` uses a direct
RFCOMM channel 2 socket with the system's pairing policy. Opening waits for
the kernel to confirm the connection. A busy socket permits one retry after
one second within the same 20-second deadline. After a radio reset the
model transport retries a busy socket on reopen at one-second intervals
for up to 30 seconds. Serial RFCOMM ports also work.

Use `thd75-repl --diagnose` for read-only inspection. It checks model,
firmware, serial identity, Bluetooth power and TNC routing, then closes.
It stops at the first error without attempting packet recovery. The USB
loader also matches the radio USB ID. Silence alone cannot identify a mode.

Use USB control for `bt off`. For PC pairing, enable Menu 930 and open
Menu 934. The experimental macOS command `bt pairing` requires USB,
`1.03.AZM`, and a verified Menu 991 round trip on that display. Start
at the English top-level Menu. The command requests Menu 934 once, checks
the countdown and monitors the screen for up to 90 seconds plus the last
capture. Confirm a matching passkey manually and return to the original
Menu to verify restoration. Recognition is unverified on hardware.

CAT startup reads the model, firmware and AE serial identity before command
dispatch. Later CAT recovery compares the retained serial/model identity before
restoring cached streaming settings or accepting further commands. A mismatched
identity blocks CAT use and reports the original and observed identities.

The binary has CAT, APRS and binary-only MMDVM connection states. CAT commands
read or change supported settings; `help`, `help <command>` and `help all`
describe their accepted arguments. An omitted band selects A; an invalid
supplied band or setter value is rejected before a radio exchange. `lock`
reports that no verified CAT key-lock operation is available.

`aprs start W1AW b 7` enters KISS on TNC data Band B with source W1AW-7.
APRS commands send checked messages, positions, objects, status and motion
updates. `aprs stop` exits KISS and re-proves CAT synchronization. Required
transmit confirmations refuse noninteractive input unless `--yes` is supplied.
APRS startup requires confirmation before entering KISS because it enables
automatic acknowledgements and query replies. Adding `digi` also enables
automatic relaying. Refusal keeps the CAT connection unchanged.
The `igate` command runs the APRS-IS bridge with a checked locality policy;
uploads wait for a matching server-verified login. It disconnects on Ctrl-C.

`dstar start <callsign>` checks the modem on an existing TH-D75 Reflector
Terminal connection. In a script or startup command the REPL first sends a
read-only CAT identity request. A responding CAT radio ends the check. After
a failed identity request the REPL probes MMDVM directly, skipping packet-mode
recovery. A command at the prompt requires an already-proved binary connection.

The check requires protocol 1 and the exact description `TH-D75 RTM1.00`.
The first status may describe the modem before mode selection. The REPL
polls twice with a two-second deadline per poll and requires the second
status to report D-STAR. It reports the mode, transmit flag and D-STAR
FIFO space. Automatic echo is disabled. The REPL sends no voice or
routing request and makes no network connection. It stops the host modem
after the check and keeps the same binary connection on success. On
failure it closes any recovered connection.
The check leaves Menu 650 unchanged. A reflector argument, an invalid
callsign, or a simultaneous gateway exit fails before discovery in batch use.

A positively identified MMDVM connection blocks CAT commands. With
`--exit-terminal-mode`, the program waits for an input line after the radio's
Menu 650 change, then reopens the retained connection and checks CAT identity
and firmware. EOF or an input failure closes the connection without reopening.
`--set-gateway-off` instead uses the CAT-capable interface, validates the exact
supported firmware schema and performs the model's verified Menu 650 update.
An interrupted MCP exchange completes its bounded protocol cleanup before the
program reports the signal and resulting radio state.

## VFO tuning

`tune a 146.520` or `tune b 446.000` selects the requested band in VFO mode
and verifies every up or down step. Start in VFO mode and choose a target
a whole number of steps away.

Add `direct` to check the full channel record before and after a short
frequency write. Select the target band in VFO mode first. Direct tuning
supports single and dual mode on K01 firmware `1.03.AZM` over USB serial
or Bluetooth. Both frequencies must lie in the same interval and on the
same receive step grid. Each interval excludes its upper end.

| Example | Range (MHz) | Mode | Shift | Reverse | RX/TX steps (kHz) |
|---------|-------------|------|-------|---------|-------------------|
| `tune a 146.905 direct` | 146.600-147 | DV | simplex | on | 5/5 |
| `tune a 222.040 direct` | 222-223.920 | FM or DV | simplex | off | 20/20 |
| `tune a 446.025 direct` | 445-447 | FM or DV | simplex | off | 12.5/25 or 25/25 |
| `tune b 145.240 direct` | 145.100-145.500 | FM or DV | minus | off | 5/5 or 10/5 |
| `tune b 145.260 direct` | 145.100-145.500 | FM | minus | off | 20/5 |
| `tune b 180.800 direct` | 174-216 | FM | simplex | off | 25/50 or 50/50 |
| `tune b 446.005 direct` | 445-447 | FM or DV | simplex | off | 5/5 |

Use USB audio and manual beaconing.
Turn off tone, fine tuning, TNC and auto information. A failed direct
tune never falls back to stepping.

Use `tune b 223.040 dv-mcp` for Band B DV simplex in single display on
USB, with reverse off, both steps at 20 kHz and both frequencies from
223.000 through 223.060 MHz. Save a backup first. A frequency change
reads page 7 and may reselect DV and restore the saved FM byte using
a full-page comparison. Allow USB to reconnect after each programming
session. The same checks apply to restoration. After an interruption
check both the live VFO and page 7 against the backup.

`tune journal` reviews a pending direct change after restart. Use
`tune restore` to return to the original frequency or `tune accept`
to keep the current settings. Restoration checks the radio identity,
selected band, display, TNC data band, the other band's tuning mode and
complete VFO record. For Band B DV at 223 MHz, restoration also checks
page 7 against its original and temporary states. A changed neighbor
blocks the restore. Stepping leaves the journal intact and may move the
VFO outside the two recorded frequencies.

## CAT monitoring

In CAT mode, `monitor` listens until Ctrl-C returns to the prompt.
`monitor 30` limits listening to 30 seconds. A meter request already in
progress finishes before shutdown. The command checks auto-information,
enables it if needed and restores the previous setting on exit. If a
partial frame prevents shutdown, the command reopens the connection and
checks the radio identity before disabling auto-information. A failure
to restore it produces a warning and ends the session. Monitoring uses
the open CAT connection and sends no RF transmission.

Verbose output announces band activity, frequency, mode, squelch and
S-meter changes. Quiet mode keeps missed-update warnings visible.
`health` reports local link state, completed and failed exchanges, timeouts,
latency in microseconds, reconnects and missed notifications. It sends no
radio command. In APRS mode, `monitor` continues to follow packets.

`health watch 5` reads the battery immediately and every five seconds
until Ctrl-C. `health watch 5 60` sets a 60-second limit. No sample
starts at or after that limit. Both arguments take positive whole
seconds. Each sample includes the current cumulative
CAT statistics, including the last and longest exchange times. The watch
skips missed ticks and completes a pending sample before stopping. Quiet
mode keeps recovery notices, errors, the last battery level, sample count
and final statistics.

Each watch allows one automatic reconnect after a disconnected battery
read on USB serial or Bluetooth. USB waits five seconds for the device
to return. Bluetooth starts immediately. The wait and reconnect share
a 20-second deadline. The driver checks the model and the original
serial identity before one fresh battery read. No settings are written.
Cached AI or GPS settings that would require replay disable this recovery.

A rejected query stops the watch. A partial frame, timeout, identity
mismatch or second disconnection that leaves CAT blocked ends the session
without another attempt. Check the connection before starting again.

## GPS position

`gps fix` checks receiver and PC output settings, then listens on the
current connection for up to two seconds. Select GGA and RMC on the
same interface as CAT. The command distinguishes disabled output, a
quiet connection and reports without a fix. It shows signed coordinates
in degrees, fix quality, satellites, altitude in meters, speed in knots
and course in degrees true when available. Positions expire ten seconds
after receipt. Coordinates appear in output history. The command leaves
settings unchanged and sends no beacon.

## Operating profiles

Choose one of four local slots, `home`, `mobile`, `travel` or `emergency`.
The name labels settings you save. No slot has built-in values or activates
automatically. Profiles cover display, audio feedback and measurement
preferences. They exclude channel data, callsigns, transmit settings and
location. Keep a complete radio backup separately.

At the CAT prompt, `profile fields` lists the supported names and labels.
Omit field names to capture all supported settings, or name just the
settings you want. The following commands create three profiles and
compare them. Save reads the radio. Import reads a raw MCP image or
a TH-D75 `.d75` file. Both require an empty slot.

```text
profile fields
profile save home
profile save mobile beep beep-volume
profile import travel saved.d75 brightness temperature
profile list
profile inspect mobile
profile compare home travel
profile diff mobile current.bin
profile diff mobile
```

To replace a saved profile, run `profile inspect mobile` immediately before
`profile replace mobile beep` or `profile replace mobile from saved.d75 beep`.
Replacement saves exactly the selected fields and removes any others from
that slot. A changed file requires another inspection.

`profile diff mobile` compares the live radio to the saved settings.
Adding a backup path compares that file instead. Only a live preview can
stage a write. Check the radio identity, values and affected pages before
applying. A matching radio needs no write.

```text
profile preview mobile
profile apply mobile
profile journal
profile rollback
```

Use `profile discard` to cancel a preview. Each profile command consumes
the previous review, including a failed command. Before writing, the
driver checks the saved profile, radio identity and original memory pages.
One recovery journal covers all four slots. It survives exit and blocks
further changes to the radio through profiles. After a restart or
interruption, follow the radio recovery instructions, then use
`profile journal` at the prompt. Check the radio identity and changes
before choosing `profile rollback` to restore the original settings or
`profile accept` to keep the current settings and remove the journal.
A changed journal requires another review. If the comparison confirmation
is missing or incomplete, rollback is blocked. Check the original backup
and current settings before accepting.

Profile files and `pending.journal` live in the private
`$XDG_STATE_HOME/thd75/profiles` directory, or
`~/.local/state/thd75/profiles` by default on Unix. Windows uses
`%LOCALAPPDATA%\thd75\profiles`. The journal includes radio identity and
original page data. Protect it like a backup.

The following operations run before radio discovery. Offline review
cannot authorize a later write, replacement or journal removal.

```sh
thd75-repl profile fields
thd75-repl profile list
thd75-repl profile import emergency backup.bin voice voice-volume
thd75-repl profile inspect emergency
thd75-repl profile compare home emergency
thd75-repl profile diff emergency current.bin
thd75-repl profile journal
```

## Offline backups

The `backup` subcommands read local raw MCP images or TH-D75 `.d75`
configuration files before radio discovery. They leave the files unchanged.
Use `backup --help` for the available operations.

```text
thd75-repl backup diff current.bin saved.d75
thd75-repl backup history backups --channel 42
thd75-repl backup preview current.bin saved.d75 radio.Beep radio.BeepVolume
thd75-repl backup channels saved.d75 --name park --mode FM --sort frequency
thd75-repl backup channels saved.d75 --group 2 --duplicates
thd75-repl backup plan current.bin edit 42 group=2 lockout=on
thd75-repl backup plan current.bin compare local.csv
thd75-repl backup plan current.bin import local.csv 2=42 3=43
```

`diff` lists the first differing byte offset and number of changed bytes
on every changed page before comparing decoded settings, group names and
regular channels. Offsets exclude any file header. Check the page list
even if no decoded settings changed. It includes saved VFO records.
If decoding fails, the page list and count remain on stdout. The command
reports the error on stderr and exits with a nonzero status.
`preview` shows only changes needed to take the named settings from the
second file, with the number of affected memory pages. It never applies
the changes. Output can include personal settings and channel names.

`history` reads regular `.bin` and `.d75` files in a directory and
`memory.bin` in its immediate subdirectories. It skips symbolic links
and reports unreadable backups. Files appear in modification-time order,
oldest first, with path order breaking ties. Each valid image is compared
with the previous valid one. Counts cover added, edited and removed
channels, changed group names and all changed 256-byte memory pages.
Use `--channel` to follow one slot across versions. File dates can change
when copying backups. Keep each radio's snapshots in its own directory.

`channels` lists populated regular channels. Filters combine, with ASCII
case ignored for name substrings and mode. Use `--hz` for an exact receive
frequency in hertz. `--duplicates` keeps channels sharing receive frequency
and mode within the filtered set. Sort by `number` (default), `frequency`,
`name` or `group`. Channel number breaks ties.

## Editing regular memories

The CAT prompt accepts `channel` commands for slots 0 through 999. Use
`ch 42` for a live read. Use `channel snapshot current.bin` to read the
whole radio after verifying model, firmware and serial identity. It saves
the raw image to a new `.bin` file and loads it into the editor. Keep this
file for recovery. Images can contain personal information.

Use `channel archive backups` to save and load a new UTC-stamped raw
snapshot in an existing directory. Use `channel history backups` or
`channel history backups 42` to review local versions without a radio
read. Select the desired file explicitly with `channel load`,
`channel restore` or `channel group-restore`.

Alternatively, load a raw or `.d75` backup from the same radio. The file
alone cannot verify serial identity. The following session previews an
edit, writes it, then reverses it.

```text
channel load current.bin
channel show 42
channel edit 42 name=City%20Park group=3 lockout=on
channel preview
channel apply
channel rollback
```

Every change previews the affected slots and page writes. Use
`channel apply` to send that one plan or `channel discard` to clear it.
Starting another editor operation clears the pending plan even if the
replacement fails. `channel preview` repeats it. For offline use, replace
`channel` with `thd75-repl backup plan current.bin` on any of the
following commands. Offline previews never change files or connect to a
radio.

```text
channel show 42
channel create 42 hz=145100000 band=vhf name=LOCAL
channel edit 42 shift=minus offset=600000 signaling=tone tone=100
channel copy 42 43
channel delete 42
channel restore saved.d75 42 43
```

Creation and copying require empty destinations. Creation starts in
simplex FM with 5 kHz steps and signaling off. Edit and delete require
programmed slots. Restore copies the selected slots exactly, including
empty slots that erase the corresponding memories.

Use lowercase keys once per command. Encode a space as `%20` and a literal
percent sign as `%25` in names and callsigns. Frequencies, steps and tones
are in hertz.

| Keys | Values |
|------|--------|
| `hz`, `band` | Receive frequency and band marker (`vhf`, `220`, `uhf`, `50`), both required for creation |
| `name`, `group`, `lockout` | Up to 16 printable ASCII bytes, 0 to 29, `on` or `off` |
| `mode`, `rx-step`, `tx-step` | Stored mode such as FM or DV and the receive and transmit steps |
| `fine`, `fine-step`, `reverse` | `on` or `off` for the switches, 20, 100, 500 or 1000 for the fine step |
| `shift`, `offset` | `simplex`, `minus`, `plus` or `minus7.6` and the offset magnitude |
| `tx` | Absolute split transmit frequency. Omit `shift` and `offset` |
| `signaling` | `off`, `tone`, `ctcss`, `dcs` or `cross` |
| `tone`, `ctcss`, `dcs`, `cross` | Tone frequency, decoder frequency, code such as `D023`, cross mode `d/o`, `t/d`, `d/c` or `t/c` |
| `ur`, `rpt1`, `rpt2`, `digital`, `code` | D-STAR callsigns, digital squelch (`off`, `code` or `call`) and squelch code |

### Batch changes and groups

Each command below previews one plan against the loaded snapshot. Use
`channel apply` only after checking the affected slots and pages. To
preview offline, replace `channel` with `thd75-repl backup plan current.bin`.

```text
channel move 42 60
channel reorder 42=43 43=44 44=42
channel sort frequency 42-44 60
channel bulk 42-44,60 group=3 lockout=on
channel delete 42 43
channel groups
channel group 2=Downtown 3=City%20Park 4=
channel group-restore saved.d75 2 3
channel duplicates
channel resolve keep 42 remove 43 44
```

Move requires a vacant destination. Reorder moves all listed sources
simultaneously and accepts an occupied destination only if that slot
also moves. Sort rearranges the selected slots in ascending `name`,
`frequency` or `group` order. Equal keys keep their original slot order.
Bulk applies the same edit fields to each selected slot. Sort, bulk,
delete and duplicate removal accept ascending inclusive ranges and
comma- or space-separated slot numbers. All selected slots must be
programmed and distinct.

`groups` lists labels and member counts. Use `group` to rename several
labels together or clear one with an empty name. Label changes leave
membership alone. Use `bulk` with `group=3` to assign the selected slots
to group 3.

`duplicates` compares receive frequency and stored mode. Review shifts,
tones, names and lockout settings before choosing a keeper. `resolve`
removes only the listed matching slots, leaving other members untouched.
The keeper's pages must still match when the plan is applied.

### Local `RepeaterBook` exports

Use an eleven-column UTF-8 CSV export with decimal MHz frequencies. Run
`channel rows local.csv` to inspect the records and their first physical
line numbers. The header occupies line 1. Import maps explicit lines to
empty channels, for example `channel import local.csv 2=42 3=43`.

`channel compare local.csv` compares programmed FM memories by the whole
trimmed callsign and exact output frequency. Review the listed input and
tone differences before selecting changes. For example,
`channel correct local.csv 42=input 43=tone 44=both` selects only the
input on 42, signaling on 43 and both on 44. A blank CSV tone leaves
that direction unchanged. Ambiguous and unmatched rows cannot be used
for corrections. Both import and correction require a separate
`channel apply` after preview.

### Verification and recovery

Apply checks the radio identity and compares complete affected pages
before writing. Each page requires matching readback. A batch can stop
partway through. Use `channel rollback` to restore the original pages or
`channel accept` to keep the current settings. After restarting, run
`channel journal` first to review the pending radio identity and affected
pages. Rollback reads those pages and requires an exact match to the
original state or to a complete prefix of the planned writes. It compares
all pages again before reversing the writes and checking each readback.
If the initial comparison stopped before the journal was confirmed,
rollback refuses to write. Compare with the backup before acceptance.
Read a fresh snapshot after a restart before planning another change.

After a partial write with a usable connection, take a fresh snapshot,
then use `channel recover fresh.bin` to determine which writes remain.
Run `channel rollback` separately to reverse them. A conflicting page
blocks recovery. An uncertain programming boundary ends the session.
Follow the radio recovery message, read a fresh image and compare it with
the original before planning a selective restore.

## Recovery files

Channel changes and direct tunes each have one pending journal shared
by the REPL and TUI. They use `channels.journal` and `tune.journal` in
`$XDG_STATE_HOME/thd75` or `~/.local/state/thd75` on Unix and
`%LOCALAPPDATA%\thd75` on Windows. Keep this directory private. The
files contain radio identifiers and may include personal settings.

The REPL syncs a journal before the first change. Exiting clears
previews and keeps journals. No command runs automatically on startup.
After an interruption, follow the link recovery instructions before
reviewing the saved operation. A replaced file requires another
review. Verified restoration or explicit acceptance removes the file
and permits a new change of that kind. Acceptance performs no radio
I/O and permanently removes the saved settings. Preserve any damaged
journal and compare a fresh snapshot with the original backup.

## Output, scripts and errors

Program messages pass through one stdout/history operation. LF separates
logical lines; other controls and non-ASCII characters use visible Rust-style
escapes. Physical lines contain at most 80 printable ASCII bytes. Wrapped
continuations begin `Continued: `. A selected timestamp prefixes every physical
line. Tracing diagnostics are separate, opt-in developer output.

`--timestamps` selects UTC. `--local-time` detects a fixed UTC offset where
available; `--utc-offset=+05:30` selects a checked explicit offset. `last`,
`last N` and `last all` replay original stored lines without adding timestamps
or recording duplicates. `--history-lines` sets capacity, default 30; zero
clears and disables retention. Output and resizing share one mutex. The first
stdout write or flush failure stops subsequent writes and is returned before
process success. Ordinary blocking terminal output has no application deadline.

```text
thd75-repl --script commands.txt
thd75-repl --script - --yes
thd75-repl check
```

Scripts preserve command order, skip blank lines and lines starting with `#`,
and stop at quit or end of input. Parse errors and ordinary CAT command errors
are printed while processing continues. Input, confirmation I/O, APRS I/O,
APRS-IS bridge, mode-restoration or connection-close failures terminate with a
failing exit status.
There is no strict-script flag. Batch D-STAR startup is rejected while loading
commands, before any connection opens. Both quit and end of input explicitly
exit APRS and close the connection; simultaneous operation and cleanup failures
retain their typed causes. Closing does not restore a persistent radio setting.

`check` evaluates eight line rules on its named samples and identifies six
other rules requiring command or source tests. Its zero exit status describes
those evaluated samples. These are local presentation rules, with no external
accessibility certification claim.

## Library examples

Argument parsing validates the complete station identity before I/O:

```rust
use thd75_repl::aprs_args::StartArgs;
# fn main() -> Result<(), Box<dyn std::error::Error>> {
let request = StartArgs::parse(&["W1AW", "b", "7"])?;
assert_eq!(request.address().to_string(), "W1AW-7");
# Ok(()) }
```

Scripts expose read-only command order or transfer their owned commands:

```rust
use thd75_repl::script::Script;
# fn main() -> Result<(), Box<dyn std::error::Error>> {
let script = Script::from_reader(&b"# setup\nhelp\nquit\n"[..])?;
assert_eq!(script.commands(), ["help", "quit"]);
# Ok(()) }
```

Pure rendering and linting can be used without a connection:

```rust
use thd75_repl::{lint, render_message};
# fn main() -> Result<(), Box<dyn std::error::Error>> {
let lines = render_message("Station: W1AW\u{1b}", None);
assert_eq!(lines, [r"Station: W1AW\u{1b}"]);
lint::check_output(&lines.join("\n"))?;
# Ok(()) }
```

`aprintln!` applies the same rendering, timestamps, history and error retention:

```rust
thd75_repl::aprintln!("Status: {}", "ready");
```

History can also retain rendered messages without writing to stdout:

```rust
use thd75_repl::{last_lines, record_output, set_history_capacity};
set_history_capacity(2);
record_output("Status: ready");
assert_eq!(last_lines(1), ["Status: ready"]);
```

## Logging and testing

Logging is disabled by default. `--log-level=debug` or `--trace` reserves a new
file with exclusive creation under the platform log directory. UTC start time
names the file; same-second collisions receive numbered suffixes, up to 1024
attempts. Existing logs are never truncated and files do not rotate. The
asynchronous tracing sink is best effort and can drop records under sustained
load; it is not a durable capture journal. `RUST_LOG` independently enables
stderr tracing.

Use the pinned workspace toolchain and `--features testing` for hardware-free
mock integration tests. The feature can be selected in any build profile.
Full-tree validation follows
[CONTRIBUTING](https://github.com/swiftraccoon/kenwood/blob/main/CONTRIBUTING.md).
GPL-2.0-or-later licensing is preserved.
