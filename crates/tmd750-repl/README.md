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
microSD card: ready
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
# Turn WLAN off; the output has the command that turns it on again:
tmd750-repl --port /dev/cu.usbmodem101 mcp wlan off
# Save the settings, memory channels and lists of the radio:
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output backup-01
# Show a setting in that backup, here Beep Volume by its menu number:
tmd750-repl mcp settings show --backup backup-01/report.json 921
# Change it on the radio:
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp settings apply --backup backup-01/report.json --apply 921=3
```

[Back up and restore](#back-up-and-restore) says how to put the saved
configuration back. This page shows the common tasks. The help has all commands
and options:

- `tmd750-repl --help`: the options, such as the port and the log
- `tmd750-repl help`: the commands at the prompt
- `tmd750-repl mcp --help`: settings, backups, memory channels, lists and files
- `tmd750-repl dstar --help`: D-STAR reflectors, with the radio as the modem
- `tmd750-repl mcp settings apply --help`: one command, here for settings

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
- Close other programs that use the same port or the Bluetooth connection, and
  before an `mcp` command also those at the other USB port. It keeps that port
  open, and ends programming mode there when its own connection fails.

### Bluetooth on macOS

Pair the radio with the Mac in System Settings, and leave DV Gateway Mode (Menu
650) Off. Then put the option in front of a command, such as
`tmd750-repl --bluetooth status`.

- The program looks for a paired radio with the name `TM-D750` or
  `stm32mp1-ex5240`. When it finds several, it lists them and ends: name one
  with `--bluetooth-address`.
- All commands of the prompt work. Of the `mcp` commands that reach the radio,
  only `probe`, `backup` and `settings apply` do. The others need USB.
- To write over Bluetooth, make the backup over Bluetooth, too. To write over
  USB, make it over USB.
- The first answer takes up to 5 seconds when the last connection ended a moment
  ago, and 20 to 24 seconds after [programming mode](#back-up-and-restore).
- When a program has left KISS mode on over Bluetooth, the radio does not answer
  there. `tnc off` over USB ends it.
- A command that fails ends the session.

## Commands at the prompt

```text
tmd750> freq b 446.100
Band B frequency: 446.100000 MHz (write and readback verified).
tmd750> memory 021
Memory 021: 446.000000 MHz FM, simplex, step 5 kHz.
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
- `squelch` lasts until the `[SQL]` control is turned or the radio starts again,
  as it does after programming mode.
- `volume` lasts only until the band begins to be heard, or until `power`,
  `display`, `bands` or `tuning`. Then it goes back to the `[VOL]` control.
- `store` saves what the band has now, which `channel` shows. The name of the
  channel stays, and its group becomes the first digit of its number. `clear`
  erases the name, too.
- `callsign` is the list for ordinary D-STAR calls (Menu 610). The callsigns of
  the DV Gateway (Menu 651) are [settings](#settings).

### Commands that can transmit

You are responsible for every transmission.

| Command | What it does |
|---|---|
| `tx a SECONDS`, `tx b SECONDS` | Transmits on that band with its present frequency, shift, mode and power, for 0.001 to 300 seconds. The display has to show the band, and it becomes the PTT band. Ctrl-C ends the transmission at once, or keeps it from beginning, and so does a terminal window that you close. Afterwards `kill` does not end a session at the prompt; `quit` does |
| `send-beacon` | Sends one APRS beacon and waits until it is out, on a busy band for up to half a minute. Set `beacon manual` and `tnc aprs` first |
| `toggle-beacons` | Turns the automatic beacons on, or off if they are on, as the `[BCON]` key does. The next change waits for a beacon first, on a free band for up to three seconds |
| `tnc aprs` | Lets the radio send beacons by itself while `beacon` is `auto` or `smart` and the beacons are on. Set `beacon manual` first |
| `tnc kiss` | Makes the radio a packet modem for another program, which is connected to the port of Menu 984 and transmits what it wants. `tnc off` ends it |
| `vox on`, `vox data` | Lets sound from the microphone, USB audio or the DATA connector start a transmission |
| `rx` | Stops transmitting. Enter it when an error says that the transmitter may still be on |

## Follow the radio

`watch` prints what `status` prints, and then each change until Ctrl-C:

```text
Band A frequency: 145.190000 MHz -> 146.520000 MHz
Band A squelch: closed -> open
```

- `watch all` adds the signal strength, which moves for as long as a band
  receives something.
- GPS data and received packets appear, too, when the radio sends them to this
  port (Menus 403 and 590).
- The radio does not report its changes. The program reads some ten values,
  waits for a tenth of a second and goes on, and so misses what is over sooner.
- It does not show whether the radio transmits, or whose D-STAR call comes in.
  After a beacon on the other band, it can show the wrong PTT band.
- Stop `watch` before any program uses programming mode, at either USB port.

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
- `apply` takes the address of a host list that the operation panel can run as a
  command, such as one with a `;`, only with `--allow-shell-commands`.
- `mcp settings compare --before FILE --after FILE` prints what differs between
  two backups or `.d750` files, or from a new radio without `--before`.

## Back up and restore

An `mcp` command that reads or writes the radio, and `dstar`, put it into
programming mode. It does not receive then, and starts again afterwards. With
WLAN (Menu 710) on, the operation panel can crash about three seconds into this
mode: the radio answers nothing more and switches itself off after three
minutes. So backups and changes refuse until WLAN is off, except a backup
without start-up pictures at the main unit's port. `dstar` and `mcp card-backup`
turn it off by themselves, and on again. If one is killed, look at Menu 710.

```sh
# WLAN off in all profiles, in a session of about a second, and later on again:
tmd750-repl --port /dev/cu.usbmodem101 mcp wlan off
tmd750-repl --port /dev/cu.usbmodem101 mcp wlan on --profile pm-off
# The settings of all profiles, the memory channels and the lists:
tmd750-repl --port /dev/cu.usbmodem101 mcp backup --output backup-01
# Also the GPS position memory and the start-up pictures, two minutes more:
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp backup --position-memory --startup-pictures --output backup-02
```

The backup is the file `report.json` in the new directory. End a run with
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
  differ: the profile in use, WLAN and DHCP, Bluetooth, USB and the interfaces,
  DV Gateway and Terminal Mode, Auto Power Off, what can make the radio transmit
  by itself, and those with an unknown number in the file. In Direct Mode or
  Terminal Mode the control band, the PTT band and the display stay, too.
- The GPS position memory and the start-up pictures stay as they are.
- `--from-file FILE.d750` takes a `.d750` file from the same type of radio. Of a
  backup from before a firmware update, `mcp export d750` makes such a file.

## Saved Wi-Fi networks

`mcp wifi` changes slots 0 to 6 of Menu 711, which `mcp backup` leaves out. All
files of these runs hold the **passwords as plain text**: keep them private.

```sh
tmd750-repl --port /dev/cu.usbmodem101 \
  mcp backup --access-points --output private-wifi
tmd750-repl mcp wifi list --backup private-wifi/report.json
tmd750-repl --port /dev/cu.usbmodem101 mcp wifi apply \
  --backup private-wifi/report.json --slot 2 --auto-reconnect off --apply
```

A new network needs `--ssid`, `--security` and, unless it is open,
`--password-stdin`, which reads the password from a file or a pipe:
`tmd750-repl mcp wifi apply --help`.

## Before and after a write

An `mcp` command with `apply` or `set` writes to the radio. With `preview` in
that place it shows the change without a radio. A write needs:

- `--backup` with a new backup of this radio. Make another one after each
  change. It also shows what the radio has kept.
- `--apply`, and `--port` with either USB port of the radio.
  `mcp settings apply` also works with `--bluetooth` on macOS, while DV Gateway
  Mode (Menu 650) is off.
- macOS or Linux, firmware 1.02 or 1.03, and radio type `K,2,1`.

First the program compares every page that it will change with the backup, and
writes nothing when one holds something else. It reads back each page that it
writes. Then it waits until the radio answers again, which takes 10 to 16
seconds over USB and 20 to 24 over Bluetooth. Ctrl-C and a closed terminal
window end a run before its first write. After that it goes on to its end.

When a run fails, its last line tells what to do:

| Last line | What to do |
|---|---|
| `may still be in programming mode` | Send no more commands. Turn the radio off and on, before anything else in this table |
| `in the wrong place` | A request was damaged on its way inside the radio. Make a new backup, [put the old one back](#back-up-and-restore) and repeat |
| `possibly written` | Give the same command with the same backup again when the radio is ready. It skips what is written already and finishes the change |
| `no longer matches the backup` | Make a new backup and repeat |
| `WLAN is on` | Give the command `mcp wlan off` and repeat, with a new backup when the line asks for one |
| `incomplete; nothing was written` | Remove the cause that the lines above name, and repeat |

Nothing is undone by itself. The [files of the run](#files-of-a-run) have each
page as it was.

## Memory channels and lists

| Command | What it lists and changes |
|---|---|
| `mcp channels` | Memory channels, also the priority channel; lists the CALL and weather channels, too |
| `mcp channel-names`, `mcp group-names` | Names of memory, CALL and weather channels, and of the groups |
| `mcp channel-groups` | The group of a memory channel |
| `mcp call-channel` | Frequencies of the CALL channels |
| `mcp vfo` | What each band uses, VFO frequencies and band limits, for each profile |
| `mcp repeater` | D-STAR repeater and hotspot lists; names and voice codes of countries and groups |
| `mcp callsign-list` | D-STAR callsign list |
| `mcp gateway-destination` | What PTT calls in Direct Mode and in Terminal Mode, for each profile |
| `mcp position` | Stored positions, and the target point of each profile; needs a backup with `--position-memory` |
| `mcp dtmf` | DTMF and EchoLink memories |
| `mcp mic-e` | Your own Mic-E type codes for radio models |

`list` prints what a backup holds, and `preview` shows a change without a radio.
To make the change, put `--port` in front of `mcp`, `apply` in place of
`preview`, and `--apply` at the end:

```sh
tmd750-repl mcp channels list --backup backup-01/report.json
# Copy channel 040 to 041, and the VFO of band A in PM Off to 042:
tmd750-repl mcp channels preview \
  --backup backup-01/report.json --store 041 040 --store 042 a
tmd750-repl --port /dev/cu.usbmodem101 mcp channels apply \
  --backup backup-01/report.json --store 041 040 --store 042 a --apply
# Program a repeater:
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --edit 043 --frequency 146.940 --mode fm --offset=-0.600 \
  --tone 88.5 --name "Club repeater" --group 12
# A D-STAR repeater with its gateway, for calls to a reflector:
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --edit 044 --frequency 145.110 --mode dv --offset=-0.600 \
  --repeater "N0CALL C" --gateway "N0CALL G" --urcall CQCQCQ
# Change some fields of a stored channel, and keep the others:
tmd750-repl mcp channels preview --backup backup-01/report.json \
  --edit 040 --offset 0 --tone off --name "Simplex"
# Add a hotspot to the list of Menu 230:
tmd750-repl mcp repeater preview --backup backup-01/report.json \
  --hotspots --add --callsign "N0CALL B" --gateway "N0CALL G" \
  --frequency 433.6125 --name "At home"
# Store a position under the lowest free number, and lead to position 1 in PM1:
tmd750-repl mcp position preview --backup backup-02/report.json \
  --add HOME 41.7147 -72.7272 --target pm1 1
```

`--store` copies a channel with its D-STAR repeaters, and the target keeps its
name and group. The command `store` at the prompt changes the group, and stores
a D-STAR channel without repeaters. `mcp repeater`, `mcp call-channel` and
`mcp vfo` have `set` in place of `apply`. The help of each command has all its
fields, such as `tmd750-repl mcp channels preview --help`.

## Start-up picture

Each profile can show a picture of yours when the radio is turned on. It is a
BMP file of 320 by 240 pixels, not compressed.

```sh
# Save the picture that is there now, from a backup with --startup-pictures:
tmd750-repl mcp export startup-picture \
  --backup backup-02/report.json --out old-picture.bmp
# Store a new one and turn Custom Start-up Screen on:
tmd750-repl --port /dev/cu.usbmodem101 mcp startup-picture apply \
  --backup backup-02/report.json --apply new-picture.bmp
```

`apply` with the old file puts the old picture back. The built-in picture
returns with `mcp settings apply` and `"Custom Start-up Screen=Off"`.

## Files of the radio and of the official program

The radio writes its configuration as a `.d750` file to the microSD card with
Menu 800, and the official program MCP-D750 saves such files.

```sh
# A file that the radio can import from its memory card (Menu 810):
tmd750-repl --port /dev/cu.usbmodem101 mcp card-backup --out for-the-card.d750
# Files made from a backup:
tmd750-repl mcp export d750 --backup backup-01/report.json --out program.d750
tmd750-repl mcp export repeater-list \
  --backup backup-01/report.json --out repeaters.tsv
# D-STAR calls, APRS stations and messages in a file of Menu 800:
tmd750-repl mcp dstar-history list --file from-the-card.d750
tmd750-repl mcp aprs-history list --file from-the-card.d750
```

- `mcp card-backup` saves all that an import replaces, also the Wi-Fi
  **passwords as plain text**. Its help says how to import the file. Every
  import empties the lists of D-STAR calls.
- `mcp export d750` makes a file as the official program saves it, or with
  `--layout radio` one as Menu 800 does. Never import it at the radio: a fill
  stands for what the backup lacks, such as the paired Bluetooth devices.
- `mcp export repeater-list`, `callsign-list` and `hotspot-list` write what the
  radio does with Menus 802, 803 and 804.

## D-STAR reflectors

`dstar start` links to a module of a D-STAR reflector. You talk there with the
microphone and the speaker of the radio:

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
- Do not press BAND SEL B meanwhile: on band B, PTT transmits over the air.
- To change the reflector meanwhile, type `link REF001C`, or `unlink` to end the
  link. All but REF reflectors need an address the first time:
  `link XRF012A xrf012.example.org`. "Link to Reflector" and "Unlink Reflector"
  in the menu of the radio do the same when you press PTT.
- Type `stop` or press Ctrl-C to end, and the program puts the settings back. If
  it cannot, or is killed, set DV Gateway Mode (Menu 650) to Off at the radio,
  and look at WLAN (Menu 710).

## Scripts, output and logs

- Errors and warnings go to stderr, everything else to stdout. There are no
  colors and no moving cursor. Lines wrap at 80 characters.
- `--timestamps` puts the time (UTC) before every line.
- Commands can come from a file: `tmd750-repl < commands.txt`. Over USB the
  session goes on after one that fails, and ends with exit code 0. Over
  Bluetooth it ends there. A script that has to know runs one command at a time.

| Exit code | Meaning |
|---|---|
| 0 | The command or the session ended without a failure |
| 1 | It was refused, failed or was cancelled, or its output could not be written |
| 2 | The command line is wrong; no radio was opened |

`--trace` writes a log with every byte that was exchanged, `--log-level info` a
shorter one. The program prints the path of the file on stderr. The log can hold
callsigns, messages and Wi-Fi passwords, and stays until you remove it.

## Files of a run

Each `mcp` command that opens a radio, except `mcp wlan` and `mcp card-backup`,
each `dstar` command and each session over Bluetooth leaves a new directory: the
one of `--output`, whose parent must exist, or one below `captures`.

- `report.json` has the result. For `mcp backup` it is the backup. When it is
  missing, the program was killed or could not save it.
- The other files hold every byte that was sent and received and, for a change,
  each page before and after.
- `dstar` leaves two backups of the radio instead: `before.d750`, and
  `before-end.d750` from its time as a modem.

They contain callsigns, messages and positions, and those of `mcp wifi` the
passwords, too. A `.d750` file that the radio wrote can have the Wi-Fi passwords
and the paired Bluetooth devices. Look into a file before you share it. On macOS
and Linux only you can read the files of a run. The program never deletes them.

[`REPORTS.md`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750-repl/REPORTS.md)
describes their fields.

## Limits

Commands without a radio read backups and `.d750` files of any TM-D750.

| System | What the program can do there |
|---|---|
| macOS | Everything |
| Linux | Everything but the test `mcp reentry-probe`; over Bluetooth only `dstar` |
| Windows | The prompt, `mcp wlan`, `mcp backup`, `mcp card-backup`, `mcp probe`, `dstar` and commands without a radio; no other `mcp` command that writes |

A radio was connected to a Mac only, never to Linux or Windows. On Linux,
`ModemManager` can take the port of the radio for some seconds. The
[library](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750#limits)
says how to prevent that.

[`HARDWARE.md`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/HARDWARE.md)
of the library lists what was tried on a radio. These were not:

- `dstar` with a reflector on the internet. With one on the same computer, a
  call that PTT began arrived there, and the radio got one.
- Loading a file of `mcp card-backup` or `mcp export` with the radio or the
  official program, and restoring a `.d750` file that one of them wrote.
