# What was tried on a radio

The tables cover one TM-D750 with firmware 1.02 and type `K,2,1` (its answers
to `FV` and `TY`). The letters name the connection.

- **M**: the USB port of the main unit
- **P**: the USB port of the operation panel
- **B**: Bluetooth, on macOS

**Same** means that a full backup made afterwards was equal to the one from
before, byte for byte.

## Firmware 1.03

On firmware 1.03, type `K,2,1`, the operation panel USB port on macOS
answered the identity and status commands. A standard backup completed,
and the identity after restart matched. All settings read by CAT agreed
with the backup in PM Off. A same-value band A volume write produced
two replies to the first readback and one to the next read.

One write of the Menu 984 page at `0x50500` got no answer and changed
nothing. The radio had to be turned off and on. The same change was
accepted later, and so were more than 3,000 other writes of pages. The
cause is not known. A session now asks such a radio again, reads the
page back and writes it once more.

With Menu 984 set to USB (Panel) at the radio, `Radio::enter_kiss` on
band A and `KissSession::exit` worked on panel USB. After a receive
timeout the radio answered CAT again with the TNC off on band A and
Gateway Off. No packets arrived during this check.

## Commands

| Tried | Over | Same |
| --- | --- | --- |
| Every reading but the weather channels (below) | M, P; B without volume, DATA connector and memory card | |
| Every setter but the clock's, with each value it takes; of the volume only some values | P; B: mode and squelch level | |
| Volume 0, 1, 2 and 100, and ten changes in a row; band and speed of the DATA connector; VOX On (Data) | M, P | |
| Volume and squelch level set by command: back at the positions of the knobs after programming mode | P | |
| A VFO record replaced with `FO` and put back | P | |
| Weather channels: all ten read, equal to their records in a backup; two recalled in Memory mode, reported by `MR` and `FO`; refused with `N` in VFO mode | P | |
| Transmitting with the PTT on either band; VOX on and off; APRS mode with one beacon | P | yes |
| KISS mode on and off with `TN`, while Menu 984 named the port of the main unit: the panel's port went on answering | P | |
| VFO reset: both USB ports gone at once and back within seconds, each answering `ID` | M, P | |

## Status and position

| Tried | Over |
| --- | --- |
| `TmD750::read_status` and `TmD750::watch` | M, P |
| 25 changes made through one port, each reported through the other: frequency, mode, power, squelch level, volume, attenuator, control and PTT band, display, beacon method, tuning mode, and squelch and signal of a weather station; also when the program gave up waiting in between | M, P |
| `TmD750::read_position` with a fix; 16 GPS sentences received among 352 readings | M, which Menu 982 named |
| `Error::NoGpsData`, because Menu 982 named the other port | P |

## Programming mode

| Tried | Over | Same |
| --- | --- | --- |
| `Radio::probe_mcp` and a full backup | M, P, B | |
| `radio::session::backup`, with the wait for the panel's port and a new identity check at the end | P | yes |
| `TmD750::read_settings`, equal to the values in a full backup; the file of `TmD750::back_up`, equal to it byte for byte | M, P | |
| `TmD750::read_memory` reads the paired devices and Wi-Fi networks that standard backups omit | P | |
| A page asked for at each of the two places that the radio refuses to read: it answered one byte, `15`. The program waited two seconds for more, and after that the radio answered nothing until it was turned off and on. This library does not ask for them | M, P | |
| One setting changed, which changed its byte only, and set back | M; back over P | yes |
| A change worked out from an old backup, stopped before its first write | M | |
| A field of each storage form; values of PM1 to PM5; a change on two pages | P; B: one byte | |
| Texts: the name of PM1, the first DV Gateway callsign of PM Off, a channel name | P, B | |
| A backup restored: a channel was cleared again; the new backup was equal to the restored one but for byte `0x5016B`, which the radio sets itself | P | |
| The later backup restored: equal, byte for byte | P | |
| A `.d750` file with the bytes of a backup restored: equal to that backup | P | |
| Reflector Terminal started and ended in PM Off | modem over B, commands over P | |

## Channels and lists

All of them were written in programming mode, unless it says otherwise.

| Tried | Over | Same |
| --- | --- | --- |
| Two channels stored by command, named in one session, and cleared | P | yes |
| A channel stored: the same bytes as by command, and read back with `ME` | P | |
| The priority channel stored: `ME Pri` and `MR band,Pri` answer `N`, stored or not; with Priority Scan on, band B went to it, in Memory mode at 162.550 MHz with an open squelch | P | |
| These channels cleared: the channel tables as before | P | |
| The band code of a channel at each limit of a range, and 5 kHz below it | P | |
| A channel moved from group 9 to 12, which changed one byte; stored by command again, it was back in group 9 | P | |
| Two memory groups renamed, and named as before | P | yes |
| CALL channels: all six equal to what `FO` reports in CALL mode; the frequency of one changed, reported by `FO`, and put back | P | yes |
| VFO memory of PM Off: equal to `FO`; one band tuned, reported by `FO`, and tuned back | P | yes |
| `VfoMemory::tune_frequency`: the same backup as after the command `FQ`, across VFO bands, the steps of band B and the ranges of Auto Repeater Offset | P | |
| Repeater list with 1,455 repeaters and its names, equal to Kenwood's list; the frequency of one changed, reported by `FO` in DR mode, and put back | P | |
| Callsign list: an entry added, read back and removed | P | yes |
| Mic-E codes: an entry written, read back and cleared | P | yes |
| DTMF and `EchoLink` memories: a channel of each written, read back and cleared | P | yes |
| Position memory, which a full backup leaves out: read while empty; a position written, which changed its record and its index byte only; removed, and all bytes as before | P | |
| Start-up pictures: all six read; one stored for a profile not in use and turned on there, which changed nothing else, and put back. Nobody has looked at one on the radio | P | yes |

## Files of the memory card

| Tried | Result |
| --- | --- |
| Configuration file, exported with Menu 800 | the header that this library writes is the same; 17 received D-STAR calls read, one of them with a position |
| Repeater list with 1,455 rows, callsign list and hotspot list without entries | the files that this library writes from the stored lists are the same, byte for byte |

## Panel Linux and QuickBoot

The operation panel runs OpenSTLinux on the STM32MP1 EX-5240 board with Linux
6.1.158. The kernel package's boot file list names the A/B device trees
`stm32mp151a-ex5240-mx-falcon-a.dtb` and `stm32mp151a-ex5240-mx-falcon-b.dtb`.

The panel uses Ubiquitous QuickBoot. The `ubiquitous-snapshot` package
`1.0-r0.10` owns `/home/root/falcon.ko`, `/home/root/snap.sh` and
`/home/root/snap_platform`; `ubiquitous-biosfiles` `1.0-r0.0` lists
`/boot/bios.bin` and `/boot/s-bios.bin`. `/etc/build` names `meta-ubiquitous`.
The kernel contains a built-in Falcon block and storage driver
(`drivers/falcon/block.c` and `storage_common.c`, `Falcon Block device
driver`), and the kernel package has `kernel/drivers/falcon/block.ko` in
`modules.builtin`. Upstream Linux 6.1 has no `drivers/falcon` directory.

`falcon.ko` is a newBSD snapshot driver built from `ubiquitous-snapshot/1.0-r0`
with the `jk-ex5240-0s` platform target and `vermagic=6.1.158 SMP preempt
mod_unload modversions ARMv7 p2v8`. It is not in `/lib/modules` or
`modules.dep`; `snap.sh` loads it on demand with `insmod`, creates
`/dev/falcon`, and controls it through `/proc/falcon`. `snap.sh` supports
QuickBoot banks `0,1,2...` and hibernation banks `0h,1h,2h...`; `snap_platform`
removes `hci_uart` and remounts `/vendor` read-only before the snapshot, then
remounts `/vendor` read-write and modprobes `hci_uart` on resume. `imgutil`
uses `/dev/falcon` for snapshot image operations, and `ex5240-Head_main` runs
`bash /home/root/snap.sh`.

The QuickBoot banks are `p16` and `p17` (`qbbank1` and `qbbank2`, 256 MiB
each, `UBIQ` at offset `0x30`). QuickBoot resume preserves `boot_id` and
uptime; it is not a cold boot. The leading explanation for the panel's ext4
corruption after installing files is a resumed kernel using stale filesystem
metadata.

Not known:

- what the Falcon driver's `learning` and `idleload` modes do; the proc files
  and script options are known, but their behavior is not verified
- where `ubiquitous-biosfiles` places `/boot/bios.bin` and `/boot/s-bios.bin`
  on the running system; the firmware 1.02 root filesystem has an empty `/boot`
- what triggers `ex5240-Head_main` to run `snap.sh`; the call is present, but
  the condition is not verified

## Only tried in the emulator

[`tmd750-emu`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu)
runs the main unit firmware without a radio. Its `radio_firmware` tests exercise
commands and settings on 1.02 and 1.03. The following checks used the emulator.

- the writes of `TmD750::change_settings`, `TmD750::change_memory`,
  `TmD750::restore` and `TmD750::change_startup_picture`; the changes in the
  tables above write their pages in the same way
- programming mode over a bad connection: requests, pages and confirmations that
  are lost, late, cut short or changed on their way, also when it begins and
  ends
- writing the last Wi-Fi slot with `TmD750::change_memory_with` and reading it
  after restart with `MemoryPart::AccessPoints`
- listening in KISS mode on panel USB at both Menu 505 settings, including
  the return to commands after a receive timeout
- reading the history of received D-STAR calls from the radio, not from a file
- a channel in narrow FM
- the answer that no memory card is ready
- setting the clock, a partial reset and a full reset
- most settings in the profiles PM1 to PM5, and most levels of the volume
- packets and waypoints that the radio passes on
- packets in both directions during a KISS session, automatic selection
  of the USB port by `TmD750::enter_kiss` and the refusal at a port
  that Menu 984 does not name
- the next call after a program was stopped in KISS mode, between two packets
  and in the middle of one
- the data band of `TN`, which the radio keeps as Menu 506 and refuses while
  that band is in DV or AM mode
- packets close together in KISS mode. Of what came at once, the radio lost all
  beyond about 3 KB. It lost a packet that came while it turned the transmitter
  on or off, which takes 20 ms, and transmitted nothing more until KISS mode
  ended: it waited for its signal processor to take that packet
- the end of KISS mode while packets waited: ten that had come 0.2 seconds
  before were all transmitted afterwards, and of five that had come at once only
  the first. Meanwhile the radio refused `TN` and `MD` with a value
- what stops the radio from answering at every port until it is switched off:
  `TX`, `TN 1` or an `ME` that erases a channel, up to 37 ms after a click of
  the tuning dial or the key `[VFO]`, `[MR]` or `[CALL]`; an `ME` that changes
  or erases the channel of a hidden band, or gives a band on it a frequency that
  it does not receive. This library does not send them then. A click up to 16 ms
  after `TX`, `TN 1`, an `RA` that switches the attenuator or an `ME` that
  erases a channel does it as well
- commands at one port while a program at another one sets the volume. The radio
  carried out some of them twice. Some that came within 15 ms were carried out
  only when the next command came, `RX` too, or not at all. A `TN 2` that was
  the first command after a change of the volume stopped the program of the main
  unit. This library sends another command right before it

## Not tried

- `TmD750::enter_kiss` with both USB ports connected
- firmware other than 1.02 and 1.03, and types other than `K,2,1`
- importing a file written by this library, at the radio (Menus 810 and 812 to
  814) or in the program MCP-D750
- restoring a file that the radio (Menu 800) or MCP-D750 wrote
- writing the paired devices and the Wi-Fi networks

## Not known

- what the three parts of `TY` mean
- why the panel's USB port was lost once after `TN 2`, which turns KISS mode on
- whether the radio goes on after it has lost a packet in KISS mode. The program
  of its signal processor does not run in the emulator
- what the flags of a paired Bluetooth device mean
- how a hotspot list with entries looks on the memory card
- how the radio shows a position that was written into its position memory

## Try it with your radio

These tests read every value that has a command, and the whole memory. They
change nothing and do not transmit. The radio starts again a few times:

```sh
TMD750_PORT=/dev/cu.usbmodem101 \
  cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture reading
```

These also change settings, channels and lists, and put them back. TX Inhibit
(Menu 110) is on meanwhile. The folder gets files with what the radio held
before, your Wi-Fi passwords included:

```sh
TMD750_PORT=/dev/cu.usbmodem101 TMD750_BACKUPS=backups \
  cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture
```
