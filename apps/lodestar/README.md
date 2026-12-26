# Lodestar

Lodestar plays calls from D-STAR reflectors (DPlus, DExtra and DCS) on iPadOS
and macOS. You can listen without a radio. To talk, connect a Kenwood TH-D75.
Lodestar relays voice between the radio and the reflector.

![lodestar_ipados](lodestar_ipados.jpg)

## Quick start

On a Mac with Xcode, Rust and [XcodeGen](https://github.com/yonaskolb/XcodeGen),
run these commands from the root of the repository.

```bash
./crates/lodestar-core/scripts/build-xcframework.sh
cd apps/lodestar
xcodegen generate
open Lodestar.xcodeproj
```

Run the scheme `LodestarMac` (macOS 26 or later) or `LodestarIPad` (iPadOS 26
or later, with your [team](#signing)). Enter your callsign and link to a
reflector to listen.

For two-way voice, connect the radio. The USB driver on iPad requires an
M-series chip.

| Device | Link | Before the first use |
| --- | --- | --- |
| Mac | Bluetooth | Turn on Menu 930, open Menu 934 and pair on the Mac within 60 seconds. (Menu 932 searches for headsets.) |
| iPad | USB-C | Turn on the driver under Settings > General > Drivers, then use a cable that carries data. |
| iPhone | none | iOS 27.3 found the radio but gave the app no serial connection. |

Choose the radio and link a reflector. In Reflector Terminal mode the relay
starts by itself. In another mode Lodestar reads and changes the radio's
settings, without a key press on the radio.

If the link to the reflector breaks, Lodestar tries three times to make it
again, after pauses of 5, 15 and 45 seconds. *Disconnect Reflector* or another
choice ends the attempts.

## The screen

The layout follows the width of the window:

- **Wide:** a map with the latest position of every station heard, the
  connection steps, the present speaker and the history. The steps shrink to one
  line while all is well.
- **Narrow** (floating window, Split View): the same in one column.

Tap a station in the list, on the map or as the present speaker for QRZ, copy
callsign, message, coordinates and Maps. A long press, or a right click on a
Mac, opens the same actions as a menu. Radio diagnostics are in the inspector,
which the toolbar shows and hides.

## In the background on an iPad

While a reflector is linked, sound and the USB relay go on with the screen off
or another app in front, which uses more battery. This also holds while a broken
link is made again. Without a link the app suspends.

## Bluetooth on a Mac

- The app starts its own signed program again as a helper, which alone uses
  Bluetooth. If a write stalls, the app ends the helper.
- The helper opens only the chosen address and the TH-D75's RFCOMM channel 2.
- A cancelled or uncertain write needs a new connection. A cancelled read loses
  no bytes.

## Signing

An iPad needs a paid Apple Developer team: copy `Signing.local.example.xcconfig`
to `Signing.local.xcconfig` and enter its ID. Only the App Store and TestFlight
need Apple's approval for DriverKit. The Simulator never loads the driver.

License: GPL-2.0-or-later OR GPL-3.0-or-later.
