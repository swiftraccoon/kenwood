# Azimuth

Azimuth is a native iPadOS and macOS control center and field guide for the
Kenwood TH-D75.

## Product tour

<p align="center">
  <a href="screenshots/01-radio-remote-control.webp">
    <img src="screenshots/01-radio-remote-control.webp" alt="Azimuth Radio workspace showing the live TH-D75 display and authenticated remote controls" width="100%">
  </a>
  <br>
  <sub>Live TH-D75 color display, all 25 authenticated controls, and negotiated capabilities. Click for the full-size view.</sub>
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
<summary><strong>Explore all six workspaces</strong>: compact gallery</summary>
<br>
<table>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/01-radio-remote-control.webp"><img src="screenshots/01-radio-remote-control.webp" alt="Radio workspace" width="100%"></a><br>
      <strong>Radio</strong><br><sub>Live LCD and authenticated 25-key remote panel.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/02-aprs-packet-activity.webp"><img src="screenshots/02-aprs-packet-activity.webp" alt="APRS operations workspace" width="100%"></a><br>
      <strong>APRS</strong><br><sub>Host-owned KISS, decoded and raw activity, counters, heard stations, map, and confirmed manual TX.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/03-if-dsp-spectrum-waterfall.webp"><img src="screenshots/03-if-dsp-spectrum-waterfall.webp" alt="IF-DSP spectrum and waterfall workspace" width="100%"></a><br>
      <strong>IF-DSP</strong><br><sub>Current-frequency physical IF capture, demodulation, spectrum, waterfall, levels, and loss diagnostics.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/04-settings-catalog.webp"><img src="screenshots/04-settings-catalog.webp" alt="TH-D75 settings catalog" width="100%"></a><br>
      <strong>Settings</strong><br><sub>Complete 400-record catalog, direct menu numbers where defined, 399 live scalar values, and one specialized bitmap.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <a href="screenshots/05-assistant-on-device-automation.webp"><img src="screenshots/05-assistant-on-device-automation.webp" alt="On-device Assistant workspace" width="100%"></a><br>
      <strong>Assistant</strong><br><sub>Approval-gated planning with on-device iPadOS dictation.</sub>
    </td>
    <td width="50%" align="center">
      <a href="screenshots/06-learn-capability-center.webp"><img src="screenshots/06-learn-capability-center.webp" alt="Azimuth learning center" width="100%"></a><br>
      <strong>Learn</strong><br><sub>Task-oriented field guides for the complete radio.</sub>
    </td>
  </tr>
</table>
</details>

## Product pillars

- **Radio at a distance.** Show the V1.03.AZM-authenticated 240×180 LCD and
  route every virtual key through the firmware's one-use full-frame guard.
- **Monitor both bands.** In Radio, choose Start in Live dashboard. Watch
  frequencies, modes, squelch thresholds and signal readings. Review battery,
  GPS fixes and APRS settings alongside CAT errors and latency. Choose Stop
  to return to the remote display.
- **Read and tune the selected VFO.** In Radio, choose Read VFO to see the
  band, frequency, battery and CAT counters. Enter the target in MHz and
  choose Tune.
  Azimuth checks the radio before and after a direct `FQ` change. Restore
  checks the same radio and tuning record before returning to the previous
  frequency. Stop APRS and IF analysis before tuning. Restore the previous
  frequency or keep the current settings before tuning again.
- **Edit regular memories.** Open Radio memories, choose Read memories
  and keep the control link connected through the radio restart. Create
  an empty slot or select a channel to edit, copy or delete. Review the
  exact field changes and confirm before writing. Use Batch to edit selected
  fields, move or swap channels, sort numbered slots, resolve duplicates,
  delete channels or rename groups. The review includes changed group names.
- **Review a backup offline.** Choose Open backup in Radio to read a raw
  500,480-byte MCP image or a complete 500,736-byte `.d75` configuration.
  Check the D-STAR repeater count and APRS settings. Search programmed
  channels by name, number or MHz. The shared-frequency filter groups
  channels by receive frequency and mode so you can compare tones, shifts
  and groups. Opening the file requires no connected radio.
- **APRS operations.** Own the KISS session, configure packet parameters,
  continuously drain and decode received AX.25, and retain counters, a packet
  journal, heard stations, a map, and the raw frames. A blank callsign keeps
  the session receive-only. Message and position transmission require explicit
  confirmation for each packet. There is no periodic beaconing or automatic
  message retry.
- **Physical IF analysis.** On iPadOS and macOS, save and read-back-verify the
  radio state, reserve Band B, and capture the real 48 kHz mono `ADC stream IN`
  feed at the current VFO frequency. On macOS, CAT `AE` proves the radio, and
  Azimuth opens the CoreAudio input only when its IORegistry USB-device ancestor
  is the same nonzero ancestor as the proved USB CDC interface. USB descriptor
  serials are not used as radio identity. Azimuth never falls back to the
  default input, a display-name match, or a sole generic USB device. USB, LSB,
  CW, and AM processing drives the spectrum, waterfall, passband, level,
  clipping, and capture-loss views. Bounded retuning uses individually
  read-back-verified UP/DW steps and restores the original frequency.
  Demodulated audio playback remains disabled
  until a safe non-radio output route is verified.
- **Every setting, understandable.** Present the complete 400-record MCP
  catalog with search, direct radio menu numbers where defined, official option
  domains, staged diffs, confirmation, stale-value protection, and read-back
  verification. The app reads all 399 scalar values; 397 use the generic live
  editor. The power-on bitmap and disruptive Menu 650/980 settings remain
  read-only there; disruptive changes are available only through a dedicated
  lifecycle on platforms where Azimuth can safely own the required transport.
  The initial connection intentionally defers the full MCP settings snapshot.
  An explicit settings read enters MCP programming mode; exiting MCP restarts
  the radio, after which Azimuth reopens and requalifies CAT automatically.
- **Ask Azimuth.** Use Apple's on-device Foundation Models framework to turn
  natural language into a typed, explainable before-and-after plan. The model
  never emits raw CAT bytes or memory offsets. Azimuth validates every item,
  presents Accept and Decline, and automatically performs the complete batch
  through the trusted radio controller only after the operator accepts it.
- **Learn the D75.** Ship an original, searchable capability guide with
  task-oriented walkthroughs and contextual help.
- **Choose the macOS control link.** Use USB-C on M-series iPads through
  USBDriverKit. On macOS, choose either the system USB serial device or an exact
  paired Bluetooth address; Azimuth keeps one CAT/MCP owner active at a time.
  USB discovery records the interface's nonzero IORegistry USB-device ancestor,
  not just a reusable `/dev/cu.usbmodem*` pathname. Every accepted CAT session
  still proves the TH-D75 model and `AE` serial; descriptor serials are not
  treated as radio identity. The Bluetooth picker shows every paired device by
  its native display name and exact address. On first use, Azimuth asks for
  macOS Bluetooth access in the foreground before launching its isolated RFCOMM
  helper; a denial leaves USB-C usable and points to Privacy & Security >
  Bluetooth. Choosing a Bluetooth device opens only that exact address, then
  requires strict CAT model and serial identity before accepting it as a TH-D75.
  If USB-C positively answers as MMDVM, Azimuth first offers a non-destructive
  handoff to the same radio over Bluetooth. Turning Menu 650 off and returning
  control to USB remains a separate, explicitly approved operation. If
  Bluetooth positively answers as MMDVM, Azimuth can offer a non-destructive
  handoff to the sole VID/PID-qualified USB-C endpoint, then accepts it only if
  CAT proves the same `AE` radio. That action changes only the selected host
  transport and leaves Menu 650 untouched. iPadOS has no second TH-D75 CAT path
  while USB-C carries MMDVM, so the app explains the manual recovery instead of
  presenting a false automatic option.

## Importing repeaters

Read memories first, then choose RepeaterBook CSV and select a local UTF-8
export of up to 8 MiB. The eleven columns in order are output frequency,
input frequency, offset, uplink tone, downlink tone, call, location, county,
state, modes and digital access.

- **Import new** assigns the selected FM rows to empty channels in file order,
  starting at the chosen slot. Search by call, place or output MHz. Review
  the assigned numbers and signaling before applying the batch.
- **Correct existing** shows differences for unique FM matches by call and
  output frequency. Choose input, tone or both for each memory. Unselected
  rows and unspecified tone directions retain their settings.

Every batch compares all affected pages before its first write and verifies
each replacement by reading it back. A neighboring edit can invalidate the
batch. Interrupted writes can leave partial changes. Follow the reported
recovery instructions and read fresh memories before planning more changes.
Review rollback shows the reverse changes on the current memory snapshot.
Rollback checks the same radio and current pages again.

## Recovering a change

Azimuth keeps separate memory and tuning records for each radio in its
private Application Support directory. A pending record blocks another
change of the same kind. A fresh read, disconnect or restart preserves it.
Reconnect to the same radio and open Change recovery in Radio.

- **Review restore** checks the radio and recorded state before reversing
  recognized changes. Leave the controls idle and stay connected. Check
  unexpected settings against a backup before proceeding.
- **Keep current settings** removes the local record and ends rollback.
  Check the radio first, especially after an interruption. If comparison
  stopped before writing, only this option is available.

## GPS and APRS positions

Enable GPS and PC output on the TH-D75. Set the PC output interface to
match the control link and select GGA and RMC. Live dashboard counts valid
sentences, including those without a fix. A current fix shows coordinates
and the available quality, satellite, altitude, speed and course values.
Azimuth retains up to 120 recent fixes in memory until Clear track or
disconnect. Map display of your track is opt-in.

Stop the dashboard and open APRS. Heard stations shows distances and
initial true bearings from the last recorded fix, with its timestamp.
Open a station to inspect its received positions from the packet journal.
KISS owns the link during APRS operation, so CAT GPS updates pause.
For a one-shot report, enter coordinates manually or explicitly select
the latest TH-D75 fix. The selected fix must still be under ten seconds
old when you confirm. An expired or cleared selection blocks transmission.
Position packets disclose your coordinates to other stations.

## Safety contract

Direct tuning requires a K01 radio on 1.03.AZM, VFO mode, manual beaconing
and USB audio. Keep tone, fine tuning, TNC and auto information off.
Both frequencies must lie on the receive step grid within a single interval.
The upper endpoint is excluded except for Band B at 223.060 MHz. Keep
the front panel idle during tuning.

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

For Band B at 223 MHz use USB and single-band display. Back up the radio
before confirming USB programming. This operation checks saved mode on
page 7, can temporarily select DV and verifies restoration. Keep USB
attached through any radio restart.

Live dashboard pauses remote controls and temporarily enables auto
information if needed. It takes the first squelch state from a radio
notification, samples signal once per opening and clears the reading to S0
at closure. Until the first notification the gate and signal are unknown.
The dashboard refreshes radio status every 15 seconds. Refused readings
appear as unavailable. GPS reports update independently of this interval.

The dashboard displays the last KISS session's activity while CAT owns
the link. During a KISS session the Radio view shows live packet counts
and the most recent packet instead. CAT health covers typed exchanges
across the connection. Missed notifications count monitor queue overflows.
Keep the radio connected while stopping so Azimuth can restore the prior
auto-information state and verify control. Leaving Radio or moving the app
out of the foreground also requests a stop.

The model cannot touch the radio. It proposes catalog setting identifiers and
typed values only. Azimuth validates them against the live catalog and retained
preconditions, presents a concrete diff, and sends nothing unless the operator
explicitly accepts it. Accepted changes use stale-value checks and verified
post-exit read-back. Menu 650, Menu 980, RF transmission, reset, and firmware
workflows remain outside the generic settings planner and require dedicated UI.
APRS and IF-DSP temporarily own the serial session, so CAT-backed screen and
settings operations resume only after their stop-and-requalification path
succeeds. Azimuth does not change Menu 650 during connection probing. On macOS,
if IF-DSP is rejected in the current radio mode while CAT is connected over
Bluetooth and the radio is also present over USB-C, it offers a dedicated
`Inspect DV Gateway and Start IF-DSP` action. Azimuth changes nothing unless
the operator explicitly accepts that action. It then inspects Menu 650, sets it
to Off only if needed, waits for any required restart, and accepts the USB-C
path only after CAT proves the same `AE` radio before starting IF capture.
Starting APRS consumes one reviewed settings snapshot that proves Menu 983
routes KISS to the selected USB-C or Bluetooth control link and that Menu 506
contains a valid Band A or Band B selection. Packet speed remains a separate
KISS setting. A route mismatch or invalid TNC band stops before packet-mode
entry. If the radio then refuses KISS in its current mode, Azimuth can offer,
behind a second confirmation, a same-radio inspection of Menu 983, Menu 506,
and Menu 650;
it changes Menu 650 only when needed and retries once with the freshly verified
band.

## Development

```bash
../azimuth-core/scripts/build-xcframework.sh
xcodegen generate
open Azimuth.xcodeproj
```

The macOS build signs the embedded Bluetooth helper after copying it and before
Xcode signs the enclosing app. This preserves exactly the sandbox and inheritance
entitlements, without the extra permissions Xcode injects during Test/Profile
builds. Other App Sandbox permissions are incompatible with
[sandbox inheritance](https://developer.apple.com/library/archive/documentation/Miscellaneous/Reference/EntitlementKeyReference/Chapters/EnablingAppSandbox.html).
The packaging tests validate the actual embedded signature, confirm the host is
sandboxed, and run a no-radio echo through the helper:

```bash
xcodebuild test -project Azimuth.xcodeproj -scheme AzimuthMac \
  -destination 'platform=macOS' \
  -only-testing:AzimuthTests/AzimuthBluetoothHelperPackagingTests
```

USBDriverKit requires a physical M-series iPad and a TH-D75. The Simulator is
for UI, assistant, catalog, and recorded-transport tests. On macOS, live IF
capture uses the explicit CoreAudio input whose nonzero IORegistry USB-device
ancestor matches the currently opened, CAT-qualified TH-D75 CDC interface.
CAT `AE`, not the USB descriptor serial, proves radio identity. A missing or
mismatched ancestor stops capture; Azimuth never substitutes the default input,
a name match, or the only USB audio device.

Lifecycle, recovery, and failure diagnostics are logged by default. Set the
scheme environment variable `AZIMUTH_VERBOSE_USB_TRACE=1` when packet-by-packet
core, transport, and doorbell tracing is needed.

Hardware acceptance tests are opt-in. On a physical iPad with the radio already
in DV Gateway/MMDVM mode, set `AZIMUTH_HARDWARE_IPAD_MMDVM_PROMPT=1` to verify
that ordinary connection stops at the recovery prompt without constructing or
running a Menu 650 operation. macOS Bluetooth-primary and destructive recovery
tests use `AZIMUTH_HARDWARE_BLUETOOTH_PRIMARY=1` and
`AZIMUTH_HARDWARE_BLUETOOTH_RECOVERY=1` respectively; see
`AzimuthCATRecoveryPromptHardwareTests` and
`AzimuthCATRecoveryHardwareTests` for the required variables.
