# Azimuth

iPadOS and macOS app for the Kenwood TH-D75 with firmware `1.03.AZM`: the
radio's screen and keys, memories, APRS, a spectrum of the received signal,
every setting, and guides.

<p align="center">
  <a href="screenshots/01-radio-remote-control.webp">
    <img src="screenshots/01-radio-remote-control.webp" alt="The Radio workspace with the screen and keys of the TH-D75" width="100%">
  </a>
  <br>
  <sub>The screen of the TH-D75 and its 25 keys. Click for the full size.</sub>
</p>

<p align="center">
  <strong>Radio</strong> ·
  <a href="screenshots/02-aprs-packet-activity.webp">APRS</a> ·
  <a href="screenshots/03-if-dsp-spectrum-waterfall.webp">IF-DSP</a> ·
  <a href="screenshots/04-settings-catalog.webp">Settings</a> ·
  <a href="screenshots/05-assistant-on-device-automation.webp">Assistant</a> ·
  <a href="screenshots/06-learn-capability-center.webp">Learn</a>
</p>

<details>
<summary><strong>All six workspaces</strong></summary>
<br>
<table>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/01-radio-remote-control.webp"><img src="screenshots/01-radio-remote-control.webp" alt="Radio workspace" width="100%"></a><br>
      <strong>Radio</strong><br><sub>Screen and keys of the radio.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/02-aprs-packet-activity.webp"><img src="screenshots/02-aprs-packet-activity.webp" alt="APRS operations workspace" width="100%"></a><br>
      <strong>APRS</strong><br><sub>Packets, counters, heard stations, map, sending.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/03-if-dsp-spectrum-waterfall.webp"><img src="screenshots/03-if-dsp-spectrum-waterfall.webp" alt="IF-DSP spectrum and waterfall workspace" width="100%"></a><br>
      <strong>IF-DSP</strong><br><sub>Spectrum, waterfall, demodulation, levels, lost samples.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/04-settings-catalog.webp"><img src="screenshots/04-settings-catalog.webp" alt="TH-D75 settings catalog" width="100%"></a><br>
      <strong>Settings</strong><br><sub>400 settings with their menu numbers and values.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/05-assistant-on-device-automation.webp"><img src="screenshots/05-assistant-on-device-automation.webp" alt="On-device Assistant workspace" width="100%"></a><br>
      <strong>Assistant</strong><br><sub>Changes proposed from plain language, written after your approval.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/06-learn-capability-center.webp"><img src="screenshots/06-learn-capability-center.webp" alt="Azimuth learning center" width="100%"></a><br>
      <strong>Learn</strong><br><sub>Guides to the features of the radio.</sub>
    </td>
  </tr>
</table>
</details>

## Quick start

On a Mac with Xcode, Rust and [XcodeGen](https://github.com/yonaskolb/XcodeGen),
run these commands from the root of the repository.

```bash
./crates/azimuth-core/scripts/build-xcframework.sh
cd apps/azimuth
xcodegen generate
open Azimuth.xcodeproj
```

1. Run the scheme `AzimuthMac` (macOS 26 or later) or `AzimuthIPad` (an iPad
   with an M-series chip and iPadOS 26 or later). An iPad needs a paid Apple
   team: copy `Signing.local.example.xcconfig` to `Signing.local.xcconfig` and
   enter its ID.
2. Connect the radio by USB-C. A Mac also reaches a paired radio over Bluetooth.
3. Choose the radio. Azimuth reads its model, firmware and serial number before
   it shows any control.

## Workspaces

| Workspace | What it does |
| --- | --- |
| Radio | Screen, keys, dashboard of both bands, direct tuning, memories, backups |
| APRS | Decoded and raw packets, heard stations, map, messages and positions |
| IF-DSP | Spectrum and waterfall of Band B, with USB, LSB, CW and AM demodulation |
| Settings | All 400 settings by name, value and menu number |
| Assistant | Settings changes from plain language, on the device |
| Learn | Guides to the features of the radio |

APRS, IF-DSP and the workspaces that use commands take turns on the radio's one
connection. Stopping one checks the radio again before the next starts.

## Connections

- One connection is active at a time. On a Mac choose the USB port or the exact
  Bluetooth address; the list shows every paired device by name and address.
- The radio is identified by the model and serial number that it reports, never
  by the name of a port or a USB descriptor.
- macOS asks for Bluetooth access at first use. Without it USB still works; the
  switch is under Privacy & Security > Bluetooth.
- A radio in DV Gateway mode (Menu 650) takes no commands on that link. On a Mac
  Azimuth offers the same radio's other link, USB or Bluetooth, which changes
  nothing on the radio. Switching Menu 650 off is a separate step that asks
  first. An iPad has one link only, so Azimuth shows what to press on the radio.
- **Quit** waits until a change of the radio is finished, APRS has ended and the
  radio has the settings back that IF-DSP changed. The window says so meanwhile.
  This takes seconds; a change of many memories over Bluetooth can take minutes.
  Reading settings or memories ends early. If something went wrong, Azimuth
  stays open and tells you.
- **An iPad** ends the connection in the same way when you leave Azimuth, and
  connects again when you come back. It allows about half a minute for that, and
  about five seconds if you swipe Azimuth away. A change that needs longer ends
  early: the radio works, but has only a part of it.
  [Undo a change](#undo-a-change) shows the way back. Stay in Azimuth while it
  changes the radio.

## Radio

- **Screen and keys.** Every key press is checked against the screen that you
  saw and is followed by a new picture (240 × 180 pixels).
- **Live dashboard.** Start shows frequency, mode, squelch and signal of both
  bands, battery, GPS and APRS settings, errors and response times. Stop,
  another workspace or the background returns to the screen. The dashboard
  pauses the keys and turns on auto information if needed; stopping puts it
  back, so keep the radio connected. Status is read every 15 seconds, the signal
  once per squelch opening; both are unknown until the squelch first changes. A
  refused reading shows as unavailable. While APRS runs, packet counts and the
  latest packet stand here.
- **Tune.** Read VFO, enter the frequency in MHz, then Tune. Restore goes back
  to the frequency before. The limits are under [Direct tuning](#direct-tuning).
- **Memories.** Read memories restarts the radio; keep the connection. Then
  create, edit, copy or delete channels. Batch edits fields of many channels,
  moves, swaps and sorts them, removes duplicates and renames groups. The
  changes are listed before anything is written.
- **Backups.** Open backup reads a memory image (500,480 bytes) or a `.d75` file
  (500,736 bytes) without a radio: search channels by name, number or MHz, and
  find channels that share a frequency and mode.

### Import repeaters

Read memories, choose RepeaterBook CSV and select a UTF-8 export of up to 8 MiB
with these columns: output frequency, input frequency, offset, uplink tone,
downlink tone, call, location, county, state, modes, digital access.

- **Import new** puts the selected FM rows into empty channels from the slot
  that you choose. Search by call, place or MHz.
- **Correct existing** compares FM channels with one match by call and output
  frequency. Choose input, tone or both for each.

All affected pages are compared before the first write and read back after each.
Review rollback takes a finished change back. A change that was cut off can
leave a part of it in the radio: see [Undo a change](#undo-a-change).

### Undo a change

Azimuth keeps the state before a change in its Application Support folder: one
record each for the memories, the settings and the tuning of a radio. That of
the settings stays only if the change was cut off or failed. A pending record
blocks the next change of its kind, also after a restart. Open Change recovery
in Radio:

- **Review restore** compares the radio with the record and reverses the change.
  Leave the keys alone meanwhile.
- **Keep current settings** deletes the record. If the comparison stopped before
  a write, this is the only choice.

## APRS

- Azimuth runs the radio's TNC in KISS mode and decodes what it receives.
- It needs Menu 983 (KISS) on the link in use and a TNC band in Menu 506. It
  reads both first and stops with an explanation if one does not fit.
- Without a callsign the session only receives. Messages and positions are sent
  one at a time, each after a confirmation. There is no beacon and no
  repetition.
- Heard stations show distance and first bearing from your last GPS fix, and
  the positions in their packets.

**Your position.** Turn on GPS and PC output on the radio, set the output to the
link in use and select GGA and RMC. The dashboard shows the fix and keeps the
last 120 in memory until Clear track or disconnect; your track appears on the
map only if you turn that on. KISS mode pauses GPS output.
A position packet takes typed coordinates or the radio's fix, which must be less
than ten seconds old when you confirm. It makes the coordinates public.

## IF-DSP

- Uses the radio's 48 kHz mono USB audio at the present frequency of Band B. The
  radio's state is read, saved and put back.
- On a Mac the audio input must belong to the same USB device as the radio that
  answered. Azimuth never uses the default input or one with a similar name.
- Retuning goes in single steps, each read back.
- Demodulated audio is not played.

## Settings

- An explicit read shows 399 values. The radio restarts afterwards, and Azimuth
  connects again.
- 397 settings can be edited: changes are staged, listed, confirmed, compared
  with the radio's present values and read back. The start-up picture, Menu 650
  and Menu 980 are read only here.

## Assistant

Apple's Foundation Models on the device turn a request into a list of settings
with their values before and after. The model names settings and values only; it
cannot send anything. Azimuth checks each item and writes after you accept.

## Direct tuning

Needs a K01 radio with firmware 1.03.AZM in VFO mode, manual beaconing and USB
audio, with tone, fine tuning, TNC and auto information off. Stop APRS and
IF-DSP first. Both frequencies must be on the receive step and in one of these
ranges (the upper end belongs only to Band B at 223.060 MHz):

| Band | MHz | Mode | Shift | Reverse | RX step (kHz) | TX step (kHz) |
|------|-----|------|-------|---------|---------------|---------------|
| A | 146.600–147 | DV | Simplex | On | 5 | 5 |
| A | 222–223.920 | FM or DV | Simplex | Off | 20 | 20 |
| A | 445–447 | FM or DV | Simplex | Off | 12.5 or 25 | 25 |
| B | 145.100–145.500 | FM | Minus | Off | 5, 10 or 20 | 5 |
| B | 145.100–145.500 | DV | Minus | Off | 5 or 10 | 5 |
| B | 174–216 | FM | Simplex | Off | 25 or 50 | 50 |
| B | 223.000–223.060 | DV | Simplex | Off | 20 | 20 |
| B | 445–447 | FM or DV | Simplex | Off | 5 | 5 |

Band B at 223 MHz also needs USB and single-band display. This change checks the
stored mode in programming mode and can restart the radio: make a backup and
keep the cable connected.

## Menu 650

Azimuth never changes Menu 650 (DV Gateway) while it connects. Four actions on a
Mac can, each after its own confirmation. Three set it to Off:

- **Turn DV Gateway Off and Use USB-C**, when the radio is in DV Gateway mode
  over USB and a Bluetooth device is paired.
- **Turn DV Gateway Off and Start IF-DSP**, when you start IF-DSP while commands
  go over Bluetooth and USB is connected too. IF-DSP needs USB.
- **Turn DV Gateway Off and Start APRS**, when the radio refuses KISS mode. It
  checks Menus 983 and 506 as well.

**Route Gateway to USB-C** sets it to Reflector Terminal and Menu 985 to USB,
when the radio is in DV Gateway mode over Bluetooth and USB is connected too.
Bluetooth then takes commands again.

In DV Gateway mode a radio gives no serial number over Bluetooth, so the one on
USB-C could be another radio. Azimuth asks you before it changes anything, and
shows the serial number of the radio on USB-C. It asks no question if that radio
took commands at the same Bluetooth address since the app started. It refuses a
radio with another serial number than that, or with its Bluetooth switched off.

## Development

```bash
xcodebuild test -project Azimuth.xcodeproj -scheme AzimuthMac \
    -destination 'platform=macOS' -test-timeouts-enabled YES
```

- The Simulator covers the interface, the assistant, the catalog and recorded
  connections. The USB driver needs an iPad with an M-series chip and a radio.
- The Mac app runs Bluetooth in a helper that is signed with the sandbox and
  inheritance entitlements alone;
  [any other one breaks inheritance](https://developer.apple.com/library/archive/documentation/Miscellaneous/Reference/EntitlementKeyReference/Chapters/EnablingAppSandbox.html).
  `-only-testing:AzimuthTests/AzimuthBluetoothHelperPackagingTests` checks it
  without a radio.
- `AZIMUTH_VERBOSE_USB_TRACE=1` in the scheme logs every USB packet.

Tests with a radio run only when a variable asks for them:

| Variable | Test |
| --- | --- |
| `AZIMUTH_HARDWARE_IPAD_MMDVM_PROMPT=1` | A radio in DV Gateway mode: connecting stops at the question |
| `AZIMUTH_HARDWARE_BLUETOOTH_PRIMARY=1` | Commands over Bluetooth on a Mac |
| `AZIMUTH_HARDWARE_BLUETOOTH_RECOVERY=1` | Changes Menu 650 on the radio |

`AzimuthCATRecoveryPromptHardwareTests` and `AzimuthCATRecoveryHardwareTests`
list the variables that go with them.
