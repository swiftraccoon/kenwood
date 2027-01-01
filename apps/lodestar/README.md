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

Choose the radio and link a reflector. In Reflector Terminal Mode the relay
starts by itself. In another mode choose *Enable Terminal Mode*. Lodestar then
sets Menu 985 (DV Gateway) and Menu 650 (DV Gateway Mode) for you. The radio
shows `PROG MCP` meanwhile and restarts. Leave it on until Lodestar has
connected to it again.

If the link to the reflector breaks, Lodestar tries three times to make it
again, after pauses of 5, 15 and 45 seconds. The window shows why the link is
gone and when the next attempt begins. A new link counts when it has held for 90
seconds; if it breaks before that, the attempt has failed. A notification says
when the link is back, or that Lodestar has given up. *Disconnect Reflector* or
another choice ends the attempts.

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

## In the background

While a reflector is linked or a link is being made, sound and relay go on with
another app in front, on an iPad also with the screen off, which uses more
battery. Without a link, also after the last attempt has failed, the app closes
the connection to the radio, and an iPad suspends the app. When you come back,
the app connects the radio again.

Auto-connect, which the settings turn on for the radio and for the reflector,
runs at the start of the app and when it comes back from the background without
a link. If only one of the two has failed while you were away, it runs for that
one. A link that you have ended stays ended.

On a Mac, *Quit Lodestar* first ends the link and closes the radio. It takes at
most 2 seconds. During *Enable Terminal Mode* it also waits until the radio has
left programming mode, which takes a few seconds. An iPad waits for that too
before it suspends the app, and the set-up goes on when you come back.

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
