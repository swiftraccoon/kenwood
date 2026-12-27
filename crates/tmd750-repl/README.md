# tmd750-repl

Reads and sets a Kenwood TM-D750 from a terminal: what both bands are doing, the
settings by menu number, memory channels and lists, backups and `.d750` files.
Its output is lines of plain text, for a screen reader, a script or a log.

## Start

Connect the radio to the computer with a USB cable and turn it on. Then, in a
copy of [this repository](https://github.com/swiftraccoon/kenwood) and with
[Rust](https://www.rust-lang.org/tools/install) installed:

```sh
cargo run -p tmd750-repl -- status
```

```text
Connected to TM-D750 firmware 1.02 on /dev/cu.usbmodem101 (type K,2,1).
Radio: TM-D750; firmware: 1.02; type: K,2,1.
Band A (PTT)
  145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz
  VFO, squelch closed, signal S0
  power High, squelch level 7, volume 40, attenuator off
Band B (control)
  446.000000 MHz DV, simplex, step 12.5 kHz, UR CQCQCQ
  Memory 021, squelch open, signal S9
  power Low, squelch level 31, volume 0, attenuator on
Display: dual band
TNC: APRS on band A
Beacon: Auto
VOX: off
DV Gateway: Off
GPS: on, PC output off
Bluetooth: on
```

`cargo build --release -p tmd750-repl` makes the program
`target/release/tmd750-repl`, which runs without `cargo`. The rest of this page
writes `tmd750-repl` for it, and `/dev/cu.usbmodem101` for the port in the first
line of the output:

```sh
# Print what changes on the radio, until Ctrl-C:
tmd750-repl watch
# Type commands at a prompt; help lists them, quit ends:
tmd750-repl
# Save the settings, memory channels and lists of the radio:
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output backup-01
# Show a setting in that backup, here Beep Volume by its menu number:
tmd750-repl mcp settings show --backup backup-01/report.json 921
# Change it on the radio:
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp settings apply --backup backup-01/report.json --apply 921=3
# Later, put the saved configuration back:
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output now
tmd750-repl --port /dev/cu.usbmodem101 mcp restore apply \
  --backup now/report.json --from backup-01/report.json --apply
```

This page shows the common tasks. The help of the program has all commands and
options:

| Command | What it explains |
|---|---|
| `tmd750-repl --help` | The options, such as the port and the log |
| `tmd750-repl help` | The commands at the prompt |
| `tmd750-repl mcp --help` | Settings, backups, memory channels, lists and files |
| `tmd750-repl mcp settings apply --help` | One command, here `mcp settings apply` |
| `tmd750-repl dstar --help` | D-STAR reflectors, with the radio as the modem |

## Connect

Without an option the program takes the TM-D750 on USB. When there is none, it
takes the paired one over Bluetooth, on macOS.

| Option | Connection |
|---|---|
| `--port PATH` | This USB port, such as `/dev/cu.usbmodem101`, `/dev/ttyACM0` or `COM5` |
| `--bluetooth` | The paired radio, even when one is on USB (macOS) |
| `--bluetooth-address ADDRESS` | The paired radio with this address (macOS, and on Linux for `dstar`) |

- The main unit and the operation panel each have a USB port, and both take
  commands. When both are connected, the program prints their paths and ends:
  name one with `--port`.
- While DV Gateway Terminal Mode is on, the port that Menu 986 selects takes no
  commands. Use the other one.
- A program for packets that was stopped can leave the radio in KISS mode, and
  then the port that Menu 984 selects takes no commands. `tmd750-repl status`
  ends KISS mode at a USB port, and says so.
- After you unplug a cable the port can have another path. A session that lost
  the radio does not open it again: start the program anew.
- Close other programs that use the same port or the Bluetooth connection.

### Bluetooth on macOS

Pair the radio with the Mac in System Settings, and leave DV Gateway Mode (Menu
650) Off.

```sh
tmd750-repl --bluetooth status
tmd750-repl --bluetooth mcp backup --output bluetooth-backup-01
```

- The program looks for a paired radio with the name `TM-D750` or
  `stm32mp1-ex5240`. When it finds several, it lists them and ends: name one
  with `--bluetooth-address`.
- All commands of the prompt work. Of the `mcp` commands that reach the radio,
  only `probe`, `backup` and `menu apply` do. The others need USB.
- To write over Bluetooth, make the backup over Bluetooth, too. To write over
  USB, make it over USB.
- The first answer takes up to 5 seconds when the last connection ended a moment
  ago, and about 20 seconds after programming mode.
- When a program has left KISS mode on over Bluetooth, the radio does not answer
  there. `tnc off` over USB ends it.
- A command that fails ends the session.

## Commands at the prompt

```text
tmd750> freq b 446.100
Band B frequency: 446.100000 MHz (write and readback verified).
tmd750> power b medium
Band B power: Medium (write and readback verified).
tmd750> memory 021
Memory 021: 446.000000 MHz FM, simplex, step 5 kHz.
tmd750> bands
Band roles: control B, PTT A.
tmd750> quit
```

A command alone shows a value; with a value it changes it, and reads it back.
Without `a` or `b` it means band A. The arrow keys bring back earlier lines of
the session, which are not saved. A command also runs once, without the prompt:
`tmd750-repl freq b 446.100`.

| To | Commands, for example |
|---|---|
| Tune | `tune 146.94 -0.6 tone 100.0`, `freq b 446.100`, `up 5`, `step 12.5`, `mode b dv` |
| Adjust a band | `power low`, `squelch 5`, `volume b 20`, `att on` |
| Use memory channels | `recall 021`, `memory 021`, `store 040`, `clear 040` |
| Set your callsigns | `callsign 1 N0CALL`, `slot 1`, `aprs-callsign N0CALL-9` |
| Set GPS and APRS | `gps on off`, `position gps`, `tnc a aprs`, `beacon manual` |
| Set the clock from the computer | `clock set -0400`, where local time is four hours behind UTC |

- `tune` sets a band completely: the frequency, a mode, an offset and a tone.
  Without a mode it takes FM, and an offset or tone that is left out is off.
  `freq` changes the frequency alone.
- When the step does not lead to the frequency of `freq`, or Menu 100 limits the
  VFO, the radio tunes to one nearby. The command then fails and names it.
- `up` and `down` move the control band, by one step or as many as they name. In
  tuning mode `memory` they go to the next channels.
- `volume` and `squelch` last until the `[VOL]` or `[SQL]` control is turned or
  the radio starts again, as it does after each `mcp` command that reads or
  writes the radio.
- `store` saves what the band has now, which `channel` shows. The name of the
  channel stays, and its group becomes the first digit of its number. `clear`
  erases the name, too.
- `callsign` is the list for ordinary D-STAR calls (Menu 610). The callsigns of
  the DV Gateway (Menu 651) are [settings](#settings).

### Commands that can transmit

You are responsible for every transmission.

| Command | What it does |
|---|---|
| `tx SECONDS` | Transmits on the PTT band with its present frequency, mode and power, for 0.001 to 300 seconds. Ctrl-C stops at once, and so does a terminal window that you close |
| `send-beacon` | Sends one APRS beacon. Set `beacon manual` and `tnc aprs` first |
| `toggle-beacons` | Turns the automatic beacons on, or off if they are on, as the `[BCON]` key does |
| `tnc aprs` | Lets the radio send beacons by itself while `beacon` is `auto` or `smart` and the beacons are on. Set `beacon manual` first |
| `tnc kiss` | Makes the radio a packet modem for another program, which is connected to the port of Menu 984 and transmits what it wants. `tnc off` ends it |
| `vox on`, `vox data` | Lets sound from the microphone, USB audio or the DATA connector start a transmission |
| `rx` | Stops transmitting. Enter it when an error says that the transmitter may still be on |

## Follow the radio

`watch` prints what `status` prints and then a line for each change, until
Ctrl-C:

```text
Band A frequency: 145.190000 MHz -> 146.520000 MHz
Band A squelch: closed -> open
```

- `watch all` adds the signal strength, which moves for as long as a band
  receives something.
- `--timestamps` in front of `watch` puts the time (UTC) before each line.
- GPS data and received packets appear, too, when the radio sends them to this
  port (Menus 403 and 590).
- The radio does not report its changes. The program reads some ten values,
  waits for a tenth of a second and goes on, and so misses what is over sooner.
- Stop `watch` before another program uses programming mode, even over the other
  USB port.

What it cannot show, such as whether the radio transmits, is described in the
library's module
[`status`](https://swiftraccoon.github.io/kenwood/kenwood_tmd750/status/).

## Settings

`mcp settings` calls each setting, value and unit what the menu of the radio
calls it:

```sh
tmd750-repl mcp settings list beep
tmd750-repl mcp settings describe 921
tmd750-repl mcp settings show \
  --backup backup-01/report.json 921 "APRS My Callsign"
tmd750-repl mcp settings preview \
  --backup backup-01/report.json "Beep Volume=Level 3" 500=N0CALL-9
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp settings apply --backup backup-01/report.json --apply \
  "Beep Volume=Level 3" 500=N0CALL-9
```

`show` prints:

```text
TM-D750 / 1.02 / K,2,1; profile in use: PM Off.
Menu 921 Beep Volume: Level 5.
Menu 500 APRS My Callsign: "N0CALL".
```

- Name a setting by its menu number or its name. Capitals, spaces and
  punctuation do not matter. When a menu holds several settings, a change needs
  the name.
- Write a value as `describe` shows it. A number can stand for a word that holds
  it: `921=3` is `Beep Volume=Level 3`. Names, messages and addresses are stored
  as you type them.
- The radio has six profiles, PM Off and PM1 to PM5, and nearly every setting
  has a value in each. A command takes the profile in use, or the one of
  `--profile pm1`.
- `apply` takes a value with which the radio may transmit without PTT or call
  for help only with `--allow-transmit`.
- `apply` takes a value with which the port in use can stop taking commands,
  such as `"650=Terminal Mode"`, only with `--allow-disconnect`. Change it back
  over the other USB port or at the radio.
- `mcp settings compare --before FILE --after FILE` prints what differs between
  two backups or `.d750` files.

`mcp menu` changes settings, too. It is for a program that works with the
numbers in memory: `describe` prints JSON, and `apply` also writes over
Bluetooth.

## Back up and restore

```sh
# The settings of all profiles, the memory channels and the lists:
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output backup-01
# Also the GPS position memory and the start-up pictures, two minutes more:
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp backup --position-memory --startup-pictures --output backup-02
```

The backup is the file `report.json` in the new directory. The radio does not
receive while the program reads, and starts again afterwards. End a run with
Ctrl-C. If the program is killed, turn the radio off and on.

To put a backup back, first make another one of the radio as it is now:

```sh
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output now
tmd750-repl mcp restore preview \
  --backup now/report.json --from backup-01/report.json
tmd750-repl --port /dev/cu.usbmodem101 mcp restore apply \
  --backup now/report.json --from backup-01/report.json --apply
```

- Both backups must come from the same model, firmware and radio type.
- These settings stay as they are on the radio, and `preview` lists those that
  differ: the profile in use, the network, Bluetooth, USB and the interfaces, DV
  Gateway and Terminal Mode, Auto Power Off, and what can make the radio
  transmit by itself.
- The GPS position memory and the start-up pictures stay as they are, too.
- `--from-file FILE.d750` takes a `.d750` file from the same type of radio. Of a
  backup from before a firmware update, `mcp export d750` makes such a file.

## Saved Wi-Fi networks

Menu 711 has seven slots numbered 0 to 6. Use a separate USB backup for
`mcp wifi`. Its report and transcripts include **plaintext passwords**.
The write journal and transcripts also contain them. Keep these directories
private. The standard backup, restore and export commands omit these networks.

```sh
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --access-points --output private-wifi
tmd750-repl mcp wifi list --backup private-wifi/report.json
tmd750-repl mcp wifi preview --backup private-wifi/report.json \
  --slot 2 --auto-reconnect off
tmd750-repl --port /dev/cu.usbmodem101 mcp wifi apply \
  --backup private-wifi/report.json --slot 2 --auto-reconnect off --apply
```

List and preview show the name, the security and Auto Reconnect of each network,
and say which slot is empty or cannot be read. To add or rename a network, give
`--ssid NAME` and `--security wpa2`, `mixed`, `wpa3` or `open`.
For a secured network also give `--password-stdin` and redirect a private
file or pipe into each invocation. Supply one line of 1 to 64 printable
ASCII bytes. Leading and trailing spaces are part of the password.
The command refuses password input from a terminal.

Use `--password-stdin` alone with the slot to change just its password.
Selecting `--security open` removes the password. Use `--clear` to remove
the entire entry. Apply compares all four pages before writing the changed
page. Make a fresh private backup before another edit.

## Before and after a write

These rules hold for every `mcp` command with `apply` or `set`. It needs:

- `--backup` with a new backup of this radio. Make another one after each
  change.
- `--apply`, and `--port` with either USB port of the radio at 9600 baud. `mcp
  menu apply` also works with `--bluetooth`.
- macOS or Linux, firmware 1.02 or 1.03, and radio type `K,2,1`. Over Bluetooth
  DV Gateway Mode (Menu 650) has to be off.

`preview` in place of `apply` or `set` shows the change without a radio.

The first lines of `mcp settings apply` describe the plan from the backup.
The program counts a page as verified only after the radio has returned the
expected bytes. After restart the program checks identity and DV Gateway Mode.
Compare a fresh backup to check which settings persisted.

The radio stops receiving. The program compares every page that it will change
with the backup and writes nothing when one holds something else. It skips a
page that an interrupted run has written already, writes every other one and
reads it back. The radio starts again, and the program waits until it answers,
some 10 to 16 seconds. Ctrl-C ends a run before its first write; after that the
run goes on to its end. A terminal window that you close does the same as
Ctrl-C.

When a run fails, its last line tells what to do:

| Last line | What to do |
|---|---|
| `may still be in programming mode` | Send no more commands. Turn the radio off and on, before anything else in this table. |
| `in the wrong place` | A request was damaged on its way inside the radio. Make a new backup, and [put the old one back](#back-up-and-restore). Then repeat. |
| `possibly written` | Once the radio is ready, give the same command with the same backup again. It skips the pages that are written already and finishes the change. |
| `no longer matches the backup` | Make a new backup and repeat |
| `incomplete; nothing was written` | Remove the cause that the lines above name, and repeat |

Nothing is undone by itself. The [files of the run](#files-of-a-run) have each
page as it was.

## Memory channels and lists

| Command | What it lists and changes |
|---|---|
| `mcp channels` | Memory channels, also the priority channel; lists the CALL and weather channels, too |
| `mcp channel-names` | Names of memory, CALL and weather channels |
| `mcp channel-groups` | The group of a memory channel |
| `mcp group-names` | Names of the memory groups and of the weather group |
| `mcp call-channel` | Frequencies of the CALL channels |
| `mcp vfo` | What each band uses, VFO frequencies and band limits, for each profile |
| `mcp repeater` | D-STAR repeater and hotspot lists; names and voice codes of countries and groups |
| `mcp callsign-list` | D-STAR callsign list |
| `mcp gateway-destination` | What PTT calls in Direct Mode and in Terminal Mode, for each profile |
| `mcp position` | Stored positions, and the target point of each profile; needs a backup with `--position-memory` |
| `mcp dtmf` | DTMF and EchoLink memories |
| `mcp mic-e` | Your own Mic-E type codes for radio models |

Most have `list`, which prints what a backup holds, `preview` and `apply` or
`set`. For example:

```sh
tmd750-repl mcp channels list --backup backup-01/report.json
# Copy channel 040 to 041, and the VFO of band A in PM Off to 042:
tmd750-repl mcp channels preview \
  --backup backup-01/report.json --store 041 040 --store 042 a
# Start with the PM Off VFO of band A and program a repeater in one change.
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --store 041 a --frequency 146.940 --mode fm --offset=-0.600 \
  --tone 88.5 --name "Club repeater" --group 12 --lockout off
# A D-STAR repeater with its gateway, for calls to a reflector:
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --store 043 a --frequency 145.110 --mode dv --offset=-0.600 \
  --repeater "N0CALL C" --gateway "N0CALL G" --urcall CQCQCQ
# Edit a stored channel in place, keeping its name, group and repeaters.
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --edit 040 --mode dv --split 446.100 --urcall CQCQCQ \
  --digital-squelch code --digital-code 7
tmd750-repl mcp channel-names preview --backup backup-01/report.json \
  --set 001 "Club repeater" --set vhf-fm "Calling" --clear 040
tmd750-repl mcp channel-groups preview \
  --backup backup-01/report.json --set 001 12
tmd750-repl mcp repeater preview \
  --backup backup-01/report.json --slot 1 --frequency 448.380
# Add a hotspot to the list of Menu 230:
tmd750-repl mcp repeater preview --backup backup-01/report.json \
  --hotspots --add --callsign "N0CALL B" --gateway "N0CALL G" \
  --frequency 433.6125 --name "At home"
tmd750-repl mcp callsign-list preview --backup backup-01/report.json \
  --add "REF001 C" REF001CL "Link reflector 1 C"
# What PTT calls in Reflector TERM Mode, which `dstar start` uses:
tmd750-repl mcp gateway-destination preview \
  --backup backup-01/report.json --reflector-terminal "use reflector"
# Tune the VFO of band B, and take the band off its memory channel:
tmd750-repl mcp vfo preview \
  --backup backup-01/report.json --tune b 223.040 --vfo-mode
# Store a position under the lowest free number, and lead to position 1 in PM1:
tmd750-repl mcp position preview --backup backup-02/report.json \
  --add HOME 41.7147 -72.7272 --target pm1 1
```

A `--store` copies the whole channel, its D-STAR repeaters too. Use fields with
one `--edit` or one `--store`. Frequencies and signed offsets are in MHz. Use
`--offset 0` for simplex, `--tone off` for no analog signaling, `--ctcss 100.0`
for CTCSS, `--dcs 023` for DCS or `--cross 88.5/D023` to send a tone and require
DCS. Run `mcp channels preview --help` for every field.

To write the previewed change, use the same arguments with `mcp channels apply`,
`--apply` and an explicit USB port. The radio must still match the backup on
each destination page and each source channel or VFO page. Only changed pages
are written. The prompt command `store` resets the group and stores a D-STAR
channel without repeaters.

## Start-up picture

Each profile can show a picture of yours when the radio is turned on. It is a
BMP file of 320 by 240 pixels, not compressed.

```sh
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp backup --startup-pictures --output backup-01
# Save the picture that is there now:
tmd750-repl mcp export startup-picture \
  --backup backup-01/report.json --out old-picture.bmp
# Store a new one and turn Custom Start-up Screen on:
tmd750-repl --port /dev/cu.usbmodem101 mcp startup-picture apply \
  --backup backup-01/report.json --apply new-picture.bmp
```

`apply` with the old file puts the old picture back. The built-in picture
returns with `mcp settings apply` and `"Custom Start-up Screen=Off"`.

## Files of the radio and of the official program

The radio writes its configuration as a `.d750` file to the microSD card with
Menu 800, and the official program MCP-D750 saves such files.

```sh
tmd750-repl mcp export d750 --backup backup-01/report.json --out program.d750
tmd750-repl mcp export d750 --layout radio \
  --backup backup-01/report.json --out radio.d750
tmd750-repl mcp export repeater-list \
  --backup backup-01/report.json --out repeaters.tsv
# The D-STAR calls that the radio has received and sent, and the last
# reflectors, from the file of Menu 800:
tmd750-repl mcp dstar-history list --file from-the-card.d750
# The received APRS stations, and the messages, from the same file:
tmd750-repl mcp aprs-history list --file from-the-card.d750
```

- `mcp export callsign-list` and `hotspot-list` write the other two lists as the
  radio does with Menus 803 and 804.
- `mcp settings show`, `mcp settings compare` and `mcp restore` read `.d750`
  files, too.
- A backup does not have every byte of a `.d750` file. `mcp export d750` prints
  how many are missing and fills them. Do not import such a file at the radio
  (Menu 810): the fill would replace the paired Bluetooth devices and the Wi-Fi
  networks, for example.
- No export overwrites a file.

## D-STAR reflectors

`dstar start` links to a module of a D-STAR reflector. You talk there with the
microphone and the speaker of the radio, which sends nothing over the air:

```sh
tmd750-repl dstar start N0CALL REF030C
tmd750-repl dstar start N0CALL XRF012A --address xrf012.example.org
```

- Connect both USB ports of the radio, that of the main unit and that of the
  operation panel: the program makes one of them a D-STAR modem. With a paired
  radio one is enough: `tmd750-repl --bluetooth dstar start N0CALL REF030C`.
- Store your callsign in Menu 651. The radio does not transmit without one.
- To talk, press PTT while the Reflector menu of the radio is on "Use
  Reflector", as on a new radio. `mcp gateway-destination` shows the choice, and
  changes it before `dstar start`. With "Echo Test" the radio repeats what you
  say, also without a reflector: `dstar start N0CALL`.
- To change the reflector meanwhile, type `link REF001C`, or `unlink` to end the
  link. All but REF reflectors need an address the first time:
  `link XRF012A xrf012.example.org`. "Link to Reflector" and "Unlink Reflector"
  in the menu of the radio do the same when you press PTT.
- Type `stop` or press Ctrl-C to end, and the program puts the settings back. If
  it cannot, or is killed, set DV Gateway Mode (Menu 650) to Off at the radio.

## Scripts, output and logs

- Errors and warnings go to stderr, everything else to stdout. There are no
  colors and no moving cursor. Lines wrap at 80 characters.
- `--timestamps` puts the time (UTC) before every line.
- Commands can come from a file: `tmd750-repl < commands.txt`. Over USB the
  session goes on after a command that fails; over Bluetooth it ends there.

| Exit code | Meaning |
|---|---|
| 0 | The command or the session ended without a failure |
| 1 | It was refused, failed or was cancelled, or its output could not be written |
| 2 | The command line is wrong; no radio was opened |

A session over USB ends with 0 even when one of its commands failed. A script
that has to know runs one command at a time.

`--trace` writes a log with every byte that was exchanged, `--log-level info` a
shorter one. The program prints the path of the file on stderr. The log can hold
callsigns and messages. Old logs stay until you remove them:

| System | Directory |
|---|---|
| macOS | `~/Library/Logs/tmd750-repl/` |
| Linux | `$XDG_STATE_HOME/tmd750-repl/` or `~/.local/state/tmd750-repl/` |
| Windows | `%LOCALAPPDATA%\tmd750-repl\logs\` |

With `RUST_LOG=kenwood_tmd750=trace,kenwood_transport=trace` in the environment
the same events go to stderr.

## Files of a run

Each `mcp` command that opens the radio, each `dstar` command and each session
over Bluetooth leaves a new directory: the one of `--output`, whose parent must
exist, or one below `captures` in the current directory.

- `report.json` has the result. For `mcp backup` it is the backup. When it is
  missing, the program was killed or could not save it.
- The other files hold every byte that was sent and received and, for a change,
  each page before and after.
- `dstar` leaves two backups of the radio instead: `before.d750`, and
  `before-end.d750` from its time as a modem.

They contain callsigns, messages, positions and settings. Check them before
sharing. Keep captures from `mcp backup --access-points` and `mcp wifi apply`
private. A `.d750` file that the radio wrote can contain both Wi-Fi passwords
and paired Bluetooth devices.
The program sends the files nowhere and never deletes them. On macOS and Linux
only you can read them.

[`REPORTS.md`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750-repl/REPORTS.md)
describes their fields.

## Limits

Writing the memory needs firmware 1.02 or 1.03 and radio type `K,2,1`. Commands
without a radio read backups and `.d750` files of any TM-D750.

| System | What works |
|---|---|
| macOS | Everything |
| Linux | Everything but the test `mcp reentry-probe` and Bluetooth, which only `dstar` takes. That has not been tried |
| Windows | The prompt, `mcp backup`, `mcp probe` and commands without a radio; no `mcp` command that writes. `dstar` has not been tried |

On Linux, `ModemManager` can take the port of the radio for some seconds. The
[library](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750#limits)
says how to prevent that.

[`HARDWARE.md`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/HARDWARE.md)
of the library lists what was tried on a radio. These were not:

- `status` and `watch` over Bluetooth, apart from a simulated radio.
- `mcp menu apply` over Bluetooth with firmware 1.03.
- `dstar start` and `dstar probe`, over USB or Bluetooth. The library calls that
  they use carried calls both ways with the firmware in an emulator, to and from
  a reflector on the same computer.
- Loading a file of `mcp export d750` with the radio or the official program,
  and restoring a file that the official program saved.
- A hotspot list with entries: the radio has written none to compare with. Its
  rows were compared with those of the firmware in an emulator. For a list of
  1,455 repeaters the exported file was the one that the radio writes, byte for
  byte.
