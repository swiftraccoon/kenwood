# What was tried on a radio

One TM-D750 of type `K,2,1` (its answer to `TY`), first with firmware 1.02 and
later with 1.03. The computer was a Mac. The letters name the connection.

- **M**: the USB port of the main unit
- **P**: the USB port of the operation panel
- **B**: Bluetooth

**Same** means that a full backup made afterwards was equal to the one from
before, byte for byte.

## Firmware 1.03

Most of this is the test suite that [you can run, too](#try-it-with-your-radio).
It ran over P, over M and over B, gave the radio the settings of a new one each
time and put everything back afterwards. The memory and every reading were then
as before, but for the squelch levels, which the radio takes from its knobs, and
the item of the menu that was selected last. Three parts did not run over B: the
commands that set something, one of which turns Bluetooth off, the examples, and
the test that fills every list, because it unpairs the computer. What is not
from the suite went over P, unless it says otherwise.

| Tried | Result |
| --- | --- |
| Every command that reads | twice the same value, and the one that is stored |
| Every command that sets something, with each value it takes, but only six levels of the volume | set, and read back |
| The commands without a method, which `protocol::cat` lists, but for `0G`, `GE` and `US` | the answers of that list |
| Tuning in each tuning mode: steps, offsets, tones, narrow FM and the ends of the ranges | as documented |
| About 11,000 steps with `UP` and `DW` | the radio confirmed four that it did not make, two of them in a row; the library sends such a one again, up to three times |
| A volume set by command, while the knobs stood at 0 | back at 0 when the band began to be heard, and after some commands, which `Radio::set_volume` lists. Readings, and steps without a signal, left it alone |
| Channels stored by command, with every field | the same in the memory |
| A repeater with its offset and tone, stored in two empty channels with `TmD750::change_memory` | a band on each of them used these values, and `TmD750::restore` emptied both |
| Every setting in each of the six profiles, with eight sets of values | read back as written, by command too |
| Every list of the memory: read, filled, saved, emptied and restored, also the Wi-Fi networks, the paired devices, the stored positions and a start-up picture | the bytes that were written |
| A file that the radio had written at Menu 800 with firmware 1.02, restored with `TmD750::restore` after the radio had got the settings of a new one and empty lists | its channel, its 1,455 repeaters and its settings were back, but for those that a restore leaves alone |
| DR mode with a repeater that was found in the list by its callsign | on its frequency |
| `TmD750::watch` | a change made by command and the signal of a weather station came as events |
| `TmD750::read_position` | the position |
| `TmD750::enter_kiss`, its end, and the next call after a program had left it on | the radio took commands again |
| 30 packets of 19 bytes in KISS mode, written to M, with a TX delay of 100 ms and a persistence of 255 | by the times that the radio transmitted, none was lost. Two that came within 30 ms were one transmission, and two that came 50 to 150 ms apart were two |
| Two programs at once, one at M and one at P, in both directions | commands went through one port while the other was in KISS mode. `TmD750::watch` at the other port ended that mode and saw what the first program changed. A call that needs programming mode was refused until the other program had closed its port |
| The examples, but for `terminal`, `reflector` and `over_bluetooth` | did what their documentation says |
| Direct Mode turned on and off, and a setting changed in it | reported by `GW` |
| Terminal Mode turned on and off while Menu 986 named the main unit, which was not connected | P took commands meanwhile |
| `TmD750::run_terminal` with the modem at M, the commands at P, a station of `dstar-station` and a reflector on the same computer | a call that PTT began at the radio arrived at the reflector. One from the reflector went to the radio; nobody noted whether it was heard |
| The same with band B alone on the display and PTT on band B | the radio was a modem, and had its own bands and display again afterwards |
| The same with the modem at P, and the commands at M or over B | a call from the reflector went to the radio, which took commands at the third connection meanwhile. No call began at the radio |
| `Radio::transmit_for`: 0.3 seconds of FM with low power on band A | refused while TX Inhibit (Menu 110) was on. Then the radio transmitted once, and received again |
| A VFO reset | the settings and channels stayed. The ports went away 1 to 1.5 seconds after the command |
| `Configuration::reset_profile` | every setting of that profile had its default, and those of the others stayed |
| `Configuration::copy_profile` | what it copied was the same in the other profile, byte for byte |
| A file with five numbers that are no value of their settings, restored with `TmD750::restore` | the radio kept its own values there, and the setting that the file changed was changed |
| WLAN turned on in one profile with `TmD750::turn_wlan_on`, and off again with `TmD750::turn_wlan_off` | nothing else changed. The radio was in programming mode for less than two seconds each time |
| The key lock, turned on by a program | the radio took commands. With the Frequency Lock of Menu 960 on, it acknowledged `UP` and stayed where it was |
| `TmD750::wait_until_ready` while the radio started | the same radio answered, and the next call worked |
| The clock | goes on from the time that was set, until 2038-01-19 03:14:07 UTC |
| A call that a signal stopped, and calls that were dropped while they read, saved, wrote and waited | nothing was half done, and the next call worked |
| Programming mode while messages were lost, one at a time: the answer to the entry, a request, a page, a write, the confirmations, and the exit or its answer | every page was read and written as it should be, and the radio started again |
| The connection over P broken in programming mode, with a cable at each port: before a request, a confirmation and a write, after a write, and before, with and after the exit | `TmD750` ended programming mode over M. Each call said what was written, the radio started again, and the next call worked |
| More than 600 starts with a cable at each port | M was away for 11.5 to 17.9 seconds, P for 3.3 to 3.6 |
| Commands sent to P during two such starts | the first answer came 12.5 seconds after the end of programming mode. 8 and 9.5 seconds after it P sent back everything that it had got until then |

What went wrong:

- With WLAN on (Menu 710) and connected, the program of the operation panel
  crashed in programming mode, 3 to 6 seconds after that was asked for. The
  panel starts its Wi-Fi again then. One part of the program reads the list of
  networks while another one has emptied it for a moment. The panel's Linux
  recorded two of the crashes: a null pointer at that place, both times. Nothing
  had been written.
  - Over P it was 3 of about 37 sessions, 7 of which were timed for it. The
    radio answered nothing more, and switched itself off 195 seconds later.
  - Over M it was 1 of 30, all timed for it. The session went on, and its end
    was confirmed 16 seconds after the crash. But the radio did not start again,
    answered nothing, and switched itself off as well. In the emulator it does
    start again when the end comes less than 15 seconds after the crash.
  - In all these sessions an SSH server was installed on the panel, which
    changes how the service for the Wi-Fi starts. With Kenwood's own service it
    was 2 of 2 over M, both timed for it. They ended about 13 seconds after the
    crash, and the radio started again.
  - None of more than 1,200 sessions with WLAN off ended like that. Over B,
    nobody tried it with WLAN on.

  So a call of `TmD750` that takes long turns WLAN off for its session.
- After one session with WLAN off the panel answered nothing. The session had
  ended as usual and P had come back, but the panel did not even answer the
  requests with which a computer opens a port, until the radio was turned off
  and on. Nothing was lost. The cause is not known.
- One write of a page got no answer and changed nothing, and the radio had to be
  turned off and on. More than 3,000 others went through. The cause is not
  known. A session now asks such a radio again, reads the page back and writes
  it once more.
- With band B alone on the display, the radio reported Terminal Mode and was no
  modem: both ports took commands. With PTT on band B, no call reached the
  program. `TmD750::run_terminal` now makes band A the control band and the PTT
  band meanwhile.
- In 16 of 25 starts, the radio did not give the first page of a start-up
  picture at once: the panel, which keeps them, still started. The page came
  18.8 seconds after the end of programming mode at the latest, after up to 4.5
  seconds of asking. A session now asks for a page for ten seconds.
- With NTP Auto Correction (Menu 951) on, the radio undid a change that a
  session had just written and read back: in 13 of 23 starts one of that
  setting, and twice one of the time zone (Menu 950). The operation panel sets
  up its clock after a start, and then stores both as they were before. It did
  so up to 24 seconds after the end of the session before. A session now writes
  such a change only when it has lasted for 25 seconds.
- In the first half second after M was back at a start, the radio ignored a VFO
  reset, 15 times of 15, although it answered questions then. It took every
  later one, and each of 11 over P. `Radio::reset` now sends an ignored one
  again.
- Over B, the first connection after programming mode failed each time, and a
  program lost 20 seconds with it. The radio starts again without ending the old
  connection, so macOS calls it connected for 5 more seconds. macOS reports
  neither the failure nor a radio that it cannot reach. A call that used
  programming mode now connects again 15 seconds after its end, and an attempt
  ends as soon as the radio is no longer connected. The radio took the new
  connection 17 to 23 seconds after that end and answered after 20 to 24.

## Firmware 1.02

### Commands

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

### Status and position

| Tried | Over |
| --- | --- |
| `TmD750::read_status` and `TmD750::watch` | M, P |
| 25 changes made through one port, each reported through the other: frequency, mode, power, squelch level, volume, attenuator, control and PTT band, display, beacon method, tuning mode, and squelch and signal of a weather station; also when the program gave up waiting in between | M, P |
| `TmD750::read_position` with a fix; 16 GPS sentences received among 352 readings | M, which Menu 982 named |
| `Error::NoGpsData`, because Menu 982 named the other port | P |

### Programming mode

| Tried | Over | Same |
| --- | --- | --- |
| `Radio::probe_mcp` and a full backup | M, P, B | |
| A full backup, with the wait for the panel's port and a new identity check at the end | P | yes |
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
| Reflector Terminal started and ended in PM Off, once with six calls of a reflector passed on to the radio. Nobody noted whether they were heard | modem over B, commands over P | |

### Channels and lists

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

### Files of the memory card

| Tried | Result |
| --- | --- |
| Configuration file, exported with Menu 800 | the header that this library writes is the same; 17 received D-STAR calls read, one of them with a position |
| Repeater list with 1,455 rows, callsign list and hotspot list without entries | the files that this library writes from the stored lists are the same, byte for byte |
| The card as a drive at P (Menu 980) | macOS read the files, although the user manual names only Windows |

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
runs the firmware of the main unit, 1.02 and 1.03, without a radio. The program
of the operation panel does not run in it. Its tests `radio_firmware` repeat
most of the above, and tried this besides:

- programming mode over a bad connection: requests, pages and confirmations that
  are late, cut short or changed on their way, or lost again and again, also
  when it begins and ends
- the end of programming mode at another port than its own when that one was in
  KISS mode or had the modem. The radio took it at once, whatever it waited for.
  A second end some milliseconds later changed nothing
- programming mode that begins while the radio transmits: its transmitter stays
  on until it starts again. This library waits for the end of a transmission
  first
- programming mode that begins during a scan, also while Priority Scan stays on
  a busy channel, and during a D-STAR call to the modem, which it ends
- a radio that was left in programming mode. It answers nothing for 15 minutes
  and then starts again by itself
- the memory card, but for its voice messages: import with Menus 810 and 812 to
  814, and export with Menus 800 and 802 to 804. The radio took a file of
  `TmD750::back_up_for_card` as a whole. Its files of the lists were those of
  this library, but for a NUL behind a text that ends with `ā`, and it read the
  library's. What an import erases, and which files the radio refuses, is in the
  documentation of `D750File` and of the module `memory::card`
- the answer that no memory card is ready
- received D-STAR calls with a position, in the sentences of a GPS receiver and
  in an APRS packet (D-PRS)
- DR mode with a hotspot, a gateway CQ, the reply to a received call, a call
  from the TX history and a digital squelch of its own, and channels in DV and
  in DR with every way to a destination
- APRS messages from `AprsMessages::send`. In APRS mode the radio sent one once
  a minute, five times or until it was acknowledged, but none that was five
  minutes old when it started. When two waited, firmware 1.02 soon sent nothing
  more until its next start. 1.03 sent both
- the APRS channel on 144.8, 223.5 and 446 MHz: the same bytes as the key
  `[M.IN]` stores, and both bands could be on it
- the network Altnet (Menu 591), and an alias of UItrace (Menu 588) with a comma
  or a hyphen
- on which frequencies each band transmits, to the last step
- reverse, on both bands and at both ends of each range of a VFO:
  `Radio::set_reverse` led to the same frequencies as the key `[REV]`, and was
  refused where the key did nothing
- a partial reset and a full reset
- every byte of a profile that was put back to its defaults: it had those of a
  new radio
- `PM.IN`, with another value for more than 300 settings of PM Off: PM1 had the
  same bytes as after `Configuration::copy_profile`
- the keys of a locked radio, which took none of them
- a radio with firmware 1.03 that found another value than 0 or 1 at the key
  lock of PM Off when it started: it reset PM 1 to PM 5 and hid every frequency
  range of PM Off. This library never writes such a value
- a radio that found 65,535 as the item of the menu that was selected last in
  the profile in use, as a damaged file can have it: a partial reset. This
  library never writes that number, and a restore keeps the one of the radio
- a channel copied to the VFO, as `[M>V]` does
- most levels of the volume
- a position that changes: with the PC output on, each call of
  `Radio::read_position` returned the next one, and none of them twice
- packets and waypoints that the radio passes on
- what the settings for APRS do: when a beacon or an object goes out, which
  messages come in and are answered, what is relayed and what is left out, and
  which commands the locks of Menu 50A refuse
- which destination PTT calls in each mode of the DV Gateway
- `TmD750::run_terminal` with the modem at P: calls that PTT begins at the
  radio, a link to a reflector that was lost and made again, and a link command
  that was dialed at the radio
- packets in both directions during a KISS session, and the refusal of
  `TmD750::enter_kiss` at a port that Menu 984 does not name
- the next call after a program was stopped in the middle of a packet in KISS
  mode
- Auto Power Off (Menu 991) in KISS mode, with firmware 1.03: the radio turned
  itself off after 30 minutes and after 3 hours, although packets went both ways
- the data band of `TN`, which the radio keeps as Menu 506 and refuses while
  that band is in DV or AM mode
- packets close together in KISS mode. Those that waited and the one on the air
  had room for 4,096 bytes together, and the radio lost one that did not fit. It
  also lost one that came 98 to 126 ms after another one, while it turned its
  transmitter on for that, and with firmware 1.02 one that came in the last 26
  ms before it turned it off. Then it transmitted nothing more until KISS mode
  began again. Of packets that came at once it took one about every 10 ms, so
  some of 15 were lost, and none of 6. `KissSession` waits until the one before
  is over, and with it the radio never stopped, in 11,989 packets
- the transmitter after a packet in KISS mode, with firmware 1.02. After 5 of
  12,891 packets it stayed on until the radio was switched off. That can also
  happen after a packet that the radio relays in APRS mode. 1.03 has it repaired
- the end of KISS mode while packets waited: ten that had come 0.2 seconds
  before were all transmitted afterwards, and of five that had come at once only
  the first. Meanwhile the radio refused `TN` and `MD` with a value. In three
  tries with firmware 1.03 it started again when it received the next packet. So
  `KissSession::exit` waits until the last one must be over
- a start in Terminal Mode with band B alone on the display: `GW` reported the
  mode, and the radio refused what it refuses in it, but it took commands at
  each port. It was a modem after the next start, with band A on the display
- what stops the radio from answering at every port until it is switched off:
  `TX`, `TN 1` or an `ME` that erases a channel, up to 37 ms after a click of
  the tuning dial or the key `[VFO]`, `[MR]` or `[CALL]`; an `ME` that changes
  or erases the channel of a hidden band, or gives a band on it a frequency that
  it does not receive; `TX` while the display hides the PTT band; `TX` for band
  A in Direct Mode, without a connection to the network. This library does not
  send them then. A click up to 16 ms after `TX`, `TN 1`, an `RA` that switches
  the attenuator or an `ME` that erases a channel does it as well
- how the PTT band can be hidden: with PTT on band B, a beacon on band A and
  then a change to one band on the display, the radio named band A and still had
  band B. It also starts with such roles when programming mode has written them.
  This library never writes them, and never transmits on a hidden band
- the same with WX Alert or Priority Scan on (Menus 107 and 134), for which the
  radio leaves the frequency of band B for a moment again and again. No reply
  shows that moment. With band B as the control band, the radio missed `TX`,
  `TN 1` and an `ME` that erases a channel, sometimes the second one, sometimes
  after more than a hundred, and transmitted nothing. With band A as the control
  band it took 200 of each, also with band B as the PTT band. It missed an `RA`
  that switches the attenuator of band B with either. This library makes band A
  the control band while it transmits, with the exception that the documentation
  of `Radio::transmit` names
- the PTT band that `BC` names. It is the band of the last transmission, also
  when that was a beacon or another packet on the other band. `TX` went out on
  the right one all the same. A `BC` with the bands that the radio names already
  was acknowledged and changed nothing. So before each `TX` this library sends
  `BC` twice: first with each role on the other band, then with the right roles
- `TX` while a band scans that is not the control band: it went out on the
  frequency that the scan had reached. While the control band scanned, the radio
  refused it. This library finds a scan on either band before `TX`
- `TX` with beacons by PTT (Menu 510). When a beacon was due and its band was
  the control band, `RX` was not answered, and the radio transmitted until its
  time-out timer ended that. In APRS mode that was so for `TX` on the other
  band. With the TNC off or in KISS mode it was so for both bands, also after a
  change of the method to Manual, and 30 seconds after APRS mode. With the other
  band as the control band each transmission ended, so this library makes that
  one the control band. Every start of the radio dropped the beacon
- `TX` when the radio then has to send a beacon, or the acknowledgment of a
  message or a relayed packet that came on the other band: that went out after
  `RX`
- `TX` while another program had the packets of KISS mode. Packets that came
  meanwhile went out after `RX` with firmware 1.03. With 1.02 they were lost,
  and no other packet went out until KISS mode ended
- a `TN` that turned APRS or KISS mode on up to 28 ms after a transmission on
  the other band. The next packet went out on the frequency of that band, and
  the radio went on transmitting after it, until it was switched off and on.
  This library turns the TNC on only when the radio has not transmitted for 100
  ms
- a change of the frequency or the display just before a packet. In the last
  0.14 seconds before a packet or a beacon there were moments at which no port
  answered `FQ` for its band, nor anything after it, until someone pressed
  `[VFO]`. `VM` for its band did the same, and more rarely `DL 1`, and no key
  ended that. While someone pressed PTT, the radio refused them and went on
  answering
- `TN 0` or `DL 1` in the last 0.11 seconds before a beacon. The radio refused
  most of them. When it took one, the beacon did not go out, and the TNC sent
  nothing more, with firmware 1.03 until the radio was switched off and on. So
  `Radio::send_aprs_beacon` returns when the beacon is out, and every other
  change waits for that, too
- when a packet that has waited in APRS mode goes out: 0.1 to 0.4 seconds after
  its band has become free with firmware 1.02, and 0.75 to 1.1 seconds after it
  with 1.03, in more than 150 tries each. A part of that time is random. So
  `Radio::set_band_display` waits for 1.5 seconds in APRS mode. In KISS mode it
  changes nothing
- D-STAR data mode, with a stand-in for the signal processor. The radio took
  data only on a band in DV or DR that the display shows, and only with a
  callsign. While data went out it refused every change, and `RX` did not stop
  it. It lost what came at the end of a call, before it took changes again, or
  during a beacon. What came during a scan went out on the frequency that the
  scan had reached
- D-STAR data for band B with WX Alert on. After 5 to 44 calls the radio went on
  transmitting until its time-out timer ended that. Until then it took no data
  and no change, and did not answer `RX`. `TmD750::run_dstar_data` turns WX
  Alert and Priority Scan off meanwhile
- the radio on a busy channel Pri with Priority Scan on: band B is the control
  band, everything can be read, and of the commands that change something the
  radio took only `AG`, `SQ`, `GP`, `TX` and `RX`. After programming mode
  band B was on 440 MHz, and no longer on its own frequency
- commands at one port while a program at another one sets the volume. The radio
  carried out some of them twice. Some that came within 15 ms were carried out
  only when the next command came, `RX` too, or not at all. A `TN 2` that was
  the first command after a change of the volume stopped the program of the main
  unit. This library sends another command right before it
- a change after a program at another port set the volume several times without
  waiting for the answers: 1 in 700 silenced the radio at every port. None of
  3,280 did when that program waited for each answer, as this library does

## Not tried

- any computer but a Mac: nothing ran on Linux or Windows, over USB or Bluetooth
- with firmware 1.03: a beacon, VOX, and more than one short transmission
- a packet or a D-STAR call over the air: none came while a program was
  connected. The calls that the radio had stored came over its DV gateway, and
  its APRS lists were empty, or held entries that this library had written
- a call from the radio to a D-STAR reflector on another computer
- a call in Direct Mode. The program of the operation panel, which connects to
  the network, does not run in the emulator
- D-STAR data over the air, and with it how fast the radio sends it
- `BC` after a beacon on the other band, `TX` with beacons by PTT, and
  `Radio::transmitting_band`
- the levels of the S-meter squelch (Menu 103) that the documentation of
  `Setting::SMeterSquelchA` names
- profiles that differ in `Setting::MicSensitivity` or
  `Setting::SqlcOutputLogic`. By the User Manual, all profiles share both. With
  the firmware in an emulator, each profile has the first one for itself
- Terminal Mode with a repeater (Menu 670)
- the sound of the USB sound device. The computer saw the device with
  firmware 1.02
- two radios at one computer
- firmware other than 1.02 and 1.03, and types other than `K,2,1`
- importing a file written by this library, at the radio (Menus 810 and 812 to
  814) or in the program MCP-D750
- restoring a file that MCP-D750 wrote
- joining a Wi-Fi network, or connecting a paired device, that this library
  stored

## Not known

- which model has which code as the second part of `TY`. A TM-D750A reports 2
- why the panel's USB port was lost once after `TN 2`, which turns KISS mode on
- whether the radio, too, loses a packet in KISS mode that comes while it turns
  its transmitter on, 31 to 49 ms after another one, and what it does then
- what the flags of a paired Bluetooth device mean
- how the radio shows a position that was written into its position memory

## Try it with your radio

Turn WLAN off first (Menu 710). `tmd750-repl` does that with `mcp wlan off`, and
says how to turn it on again. Turn D-STAR data mode off as well (F, then FROM,
in DV or DR mode): the radio would transmit the commands for one of its ports.
These tests read every value that has a command, and the whole memory. They
change nothing and do not transmit. The radio starts again a few times:

```sh
TMD750_PORT=/dev/cu.usbmodem101 \
  cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture reading
```

With `--features bluetooth`, `TMD750_PORT` can be the address of a paired radio.

These also change settings, channels and lists, and put them back. TX Inhibit
(Menu 110) is on meanwhile. Turn both `[VOL]` controls down first: the squelch
is open at times. The folder gets files with what the radio held before, your
Wi-Fi passwords included:

```sh
TMD750_PORT=/dev/cu.usbmodem101 TMD750_BACKUPS=backups \
  cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture
```

With a cable at each USB port, two programs use the radio at once, and D-STAR
data mode is on for a moment without any data. When `TMD750_PORT` is the one of
the operation panel, the main unit is a D-STAR modem for a moment, too, and gets
two silent calls with made-up positions.

The tests in `commands` and `tasks` print the name of each of their checks. Put
such a name into `TMD750_ONLY` and the module after `--nocapture` to run only
that check.

When a test is interrupted or cannot put the radio back, the file
`not put back.d750` stays in the folder of this test, and no other test changes
the radio. Turn the radio off and on if it does not answer. Then put everything
back with this file:

```sh
TMD750_PORT=/dev/cu.usbmodem101 \
  TMD750_PUT_BACK="backups/tasks-1798486225/not put back.d750" \
  cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture \
  an_interrupted_test_is_undone
```

No file holds the clock. The example `clock` sets it.
