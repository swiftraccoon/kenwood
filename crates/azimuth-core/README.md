# azimuth-core

The Rust side of
[Azimuth](https://github.com/swiftraccoon/kenwood/tree/main/apps/azimuth), the
iPad and Mac app for the Kenwood TH-D75. It talks to the radio: screen and keys,
settings, memories, frequency, APRS and IF capture. The Swift side of the app
provides the connection and shows the results.

## Quick start

On a Mac with Xcode and Rust, from the root of the repository:

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios \
    aarch64-apple-darwin x86_64-apple-darwin
./crates/azimuth-core/scripts/build-xcframework.sh
```

The script writes the library for iPad, simulator and Mac to
`apps/azimuth/AzimuthCore.xcframework`, and its Swift interface to
`apps/azimuth/Generated/AzimuthCore.swift`. The app compiles that file as one
of its own, so nothing is imported. Run the script again after a change in Rust.

Press a key of the radio, in Swift:

```swift
let session = try await AutomationController.connect(
    transport: transport, // your open connection
    recoveryDirectory: directory.path // in Application Support
)
let picture = try await session.captureScreen()
show(picture.rgba8888) // 240 x 180 pixels, four bytes each
let tap = try await session.guardedTap(leaseId: picture.leaseId, key: .menu)
show(tap.screen.rgba8888)
try await session.close()
```

The key is pressed only if the radio still shows that picture. Xcode shows the
description of each type and method (Option-click).

## Sessions

An `AutomationController` is a session with one radio, from `connect` to
`close`.

- `connect` reads model, firmware and serial number. It refuses every firmware
  but `1.03.AZM`.
- A session does one call after the other; the next ones wait. If the session
  ends first, they throw `ControllerClosed`: nothing was sent for them.
- APRS, IF capture and the dashboard keep the connection to themselves: other
  calls return an error until you stop them.
- After these three, and after a change of settings, memories or frequency, the
  session checks the firmware again. If that fails, it has ended: connect again.
- `close` finishes the calls before it, ends APRS, puts back what IF capture
  changed, and throws if something of that is left in the radio. A session that
  ended by itself has done the same, and `close` tells how it ended. If you only
  drop the object, you learn of nothing.
- `close` does not wait for a whole read of settings or memories: it ends after
  its page. A change is finished first; one of many memories takes minutes over
  Bluetooth.
- `endEarly` is for an app that has no more time. A change ends after its page
  too, and the radio leaves programming mode within a second. The call throws
  `EndedEarly` with the changed pages about five seconds later. Then `close`.

## Threads

| Code | Runs on |
|---|---|
| A session, and its calls to your `ByteTransport` | One background thread for all sessions |
| `async` methods | Swift's thread pool, never the main thread |
| Other methods | The thread that calls them |

- `pendingChanges`, `inspectBackup`, `settingCatalog`, `processPcm` and the
  methods of `MemoryBook` read files or compute: call them off the main thread.
- Cancelling a Swift task does not stop a call. It goes on and returns its
  result. Use the method that stops it, such as `stopAprs`.

## Connection

The app has a class with the protocol `ByteTransport`: write, read, close,
reopen, set the speed, and tell the interface. The protocol states the rules.

On a Mac, `BluetoothByteTransport` does this work for Bluetooth, and
`discoverPairedBluetoothDevices` lists the paired devices. Both need the program
`AzimuthBluetoothHelper` beside the app's executable.

Before `connect`, find out what answers on the open connection:

```swift
switch try await RadioLinkCheck(transport: transport).run() {
case .commands: break // connect can begin
case .dstarModem: explainMenu650() // the radio is in DV Gateway mode
case .nothing: explainConnection() // no TH-D75 answers
}
```

- `run` also ends a packet mode (KISS) that another program left on.
  `takesCommands` only asks for the model: use it to wait for a radio that
  restarts. `identify` tells which radio it is, whether its Bluetooth is on, and
  whether Azimuth works with its firmware. `cancel` stops all three.
- In DV Gateway mode (Menu 650) the radio takes commands on its other interface
  only. `disableDvGateway`, `DvGatewayRecoveryOperation` and
  `DvGatewayUsbRoutingOperation` change the mode from there. Each needs the
  serial number of the radio that it may change. The D-STAR modem tells none, so
  let the user confirm the number that `identify` read on the other interface.

## Settings

```swift
let read = try await session.readSettingValues(settingIds: ["radio.Beep"])
let report = try await session.applySettingChanges(changes: [
    SettingChange(
        settingId: "radio.Beep",
        snapshotId: read.snapshotId,
        expectedValue: read.values[0].value,
        desiredValue: .boolean(value: true)
    )
])
```

Nothing is written if the radio has other values than those that were read. A
change that was cut off can be undone: see [Recovery files](#recovery-files).

`settingCatalog` lists all 400 settings with menu number, kind and choices,
without a radio. Values are those in the radio's memory; for coordinates use
`decodeSettingDisplayValue` and `encodeSettingDisplayValue`.

## Memories and frequency

```swift
let book = try await session.programMemories(preview: nil) // only reads
var memory = try book.newMemory(number: 10)
memory.receiveMhz = "146.520"
memory.name = "CALL"
let preview = try book.previewMemory(candidate: memory, create: true)
show(try preview.differences()) // let the user confirm
let changed = try await session.programMemories(preview: preview)
let undo = changed.rollbackPreview() // write this one to go back

let now = try await session.vfo(action: .read)
_ = try await session.vfo(action: .tune(band: now.band, mhz: "146.550"))
_ = try await session.vfo(action: .restore)
```

`previewBatch` changes, moves, sorts and deletes many memories, and `repeaters`
reads a `RepeaterBook` file.

## Recovery files

Before a change, the old state goes into a file in `recoveryDirectory`: one each
for the memories, the settings and the frequency of a radio. Until it is gone,
the next change of that kind is refused, also after a restart of the app.

`pendingChanges` lists these files, and `resolveChange` keeps or undoes the
change of one. An undo removes the file, and so does a change of settings that
went well.

## Dashboard, APRS and IF capture

```swift
let dashboard = DashboardSession()
async let ended: Void = session.monitorDashboard(session: dashboard)
// Read dashboard.snapshot() and dashboard.position() as often as you like.
dashboard.stop()
try await ended

let menus = try await session.readSettingValues(
    settingIds: ["radio.KissModeInterface", "aprs.TncDataBand"])
_ = try await session.startAprs(
    config: config,
    authority: .settingsSnapshot(
        snapshotId: menus.snapshotId, expectedKissInterface: .usb))
let aprs = session.aprsSnapshot(afterSequence: nil) // stations and packets
_ = try await session.stopAprs()

_ = try await session.prepareIfDsp()
let processor = try IfDspProcessor(
    configuration: IfDspConfiguration(mode: .usb, filterHz: nil))
let frame = try processor.processPcm(samples: samples) // mono, 48 kHz, -1 to 1
_ = try await session.restoreIfDsp()
```

`sendAprsMessage` and `sendAprsPosition` transmit, once per call: ask the user
first. For IF capture, the app records the USB audio of the radio.

## In Rust

The catalog, the checks, backups and the IF processor need no radio:

```rust
use azimuth_core::{AprsSessionConfig, setting_catalog};

let catalog = setting_catalog()?;
let beep = catalog.iter().find(|setting| setting.id() == "radio.Beep");
assert_eq!(beep.ok_or("no such setting")?.display_name(), "Beep");

let receive_only = AprsSessionConfig::default().validate()?;
assert!(receive_only.source().is_none());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Limits

- Firmware `1.03.AZM` only. No call changes a menu of a radio with another
  firmware.
- iPadOS 26 and macOS 26 or later. Bluetooth works on a Mac only, with one
  connection per process.
- If the connection breaks during a write, a part of the change can remain. The
  error names the memory pages.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
