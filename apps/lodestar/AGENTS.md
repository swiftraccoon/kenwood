# Lodestar (iPadOS + native macOS app: not iPhone, not Mac Catalyst)

**Never run window-hosting GUI experiments unattended** (NSWindow-in-XCTest
probes, launching the app binary from a background shell, AppleScript window
manipulation): a window-hosting test host SIGKILLed mid-layout trips the
userspace watchdog and takes down the WindowServer with the whole GUI session.
Layout behavior that needs a live window is verified by a human running the app
from Xcode; pure logic goes in unit tests (`RailState`-style), and that is the
only automated layout-test layer.

The README says how to build the app and what it does. The contracts stand in
the doc comments, and those of CAT, reflectors and MMDVM in `lodestar-core`.
Here are the rules and pitfalls that have no other place.

## Dev loop

- After a change in Rust, run
  `./crates/lodestar-core/scripts/build-xcframework.sh`. After a new Swift file
  or a change of `project.yml`, run `xcodegen generate` in `apps/lodestar`.
- Tests and the build check for an iPad, from `apps/lodestar`:

  ```bash
  xcodebuild test -project Lodestar.xcodeproj -scheme LodestarMac \
      -destination 'platform=macOS' -test-timeouts-enabled YES
  xcodebuild build -project Lodestar.xcodeproj -scheme LodestarIPad \
      -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO
  ```

- `xcodebuild -quiet` suppresses the test summary in current Xcode; run
  unquieted and grep for `Executed N tests` / `** TEST SUCCEEDED **`.
- Use `-jobs 2` for interactive builds; a full-parallel build pushes the machine
  into memory pressure.
- SourceKit reports phantom "Cannot find type" errors for cross-file Swift types
  here. xcodebuild is the only authority; do not chase them.

## Xcode project

- **Never hand-edit `Lodestar.xcodeproj`**: XcodeGen 2.42+ makes it from
  `project.yml`. It also rewrites the tracked `Info.plist` of `iPad`, `macOS`
  and `USBProbe`, so a commit with `project.yml` must include them.
- `Generated/LodestarCore.swift` is compiled into both app targets, so its
  functions are module-scoped globals. `NSObject.version` shadows `version()`:
  subclasses of `XCTestCase` must write `Lodestar.version()`.
- The xcframework wraps a **static** library: set `embed: false`.
- Both app targets set `PRODUCT_MODULE_NAME: Lodestar`, so that
  `@testable import Lodestar` resolves for either. The product names stay
  different, because Xcode derives `TEST_HOST` from them.
- iPadOS 26 and macOS 26 are the minimum: no `#available` gates.

## Platform scope (do not relitigate without a new Apple document)

- Lodestar has no verified iPhone control path. An iPhone 17 Pro on iOS 27.3
  discovered the TH-D75 running `1.03.AZM` in Menu 934 without a serial
  connection to the app. Earlier USB CDC tests matched the device but returned
  `kIOReturnNotPermitted` on open. Require a successful CAT exchange before
  reporting control.
- The iPhone USB **audio** path is independent of control. The radio enumerated
  as USB audio input "ADC stream IN" and iOS routed recording from it.
- **Never query audio formats through a temporary `AVAudioEngine`**:
  `AVAudioEngine().inputNode.inputFormat(forBus: 0)` is a use-after-free (ARC
  frees the engine once `.inputNode` returns; the back-pointer is unretained)
  and crashes in `AVAudioIONodeImpl::AUI()`. Derive formats from the activated
  `AVAudioSession` instead. A long-lived dormant engine is also wrong: its
  inputNode format does not track route changes and dealloc races config-change
  callbacks.

## Connection to the radio

- **Never cancel a task that writes to the radio.** A cancelled write kills the
  helper that owns Bluetooth, and the link with it.
- **Never cancel a `RadioUpdate` or close its transport.** The radio would stay
  in programming mode and look dead. Quit and the background wait for its end,
  not for the restart after it. When an iPad has no time left, `endUpdateNow()`
  blocks the main thread, so nothing in an update may need the main actor.
- Never start a task for each event or each piece of data: tasks overtake each
  other. One `AsyncStream` with one reader keeps the order. Cancelling that
  reader ends the stream for every later one, also `stateStream`.
- Opening over Bluetooth has 22 seconds in `IOBluetoothTransport`, around the 20
  seconds of the helper in `bluetooth_mac.m`. Change both together.
- **Native Bluetooth needs the binary signed** (the ad-hoc identity will do) and
  `NSBluetoothAlwaysUsageDescription` in the macOS Info.plist. Without both, Run
  either errors "must be code-signed" or the first Bluetooth call silently
  fails.

## USB driver for the iPad

- **Never add `IOMatchCategory` or `IOProbeScore`** to the personalities in
  `Driver/Info.plist`: their keys give the score that outranks the drivers of
  the system.
- The selectors, and the events of the log, stand in `USBSerialLink.swift` and
  in the driver. Change both sides together.
- iPadOS finds and loads the driver in the app; no call activates it. A new
  version only takes effect after the radio is unplugged and replugged. A
  missing Drivers toggle in Settings has been an iPadOS bug; the fix is updating
  iPadOS, not the app.
- The bundle ID of the driver must begin with that of the app; Apple enforces
  this at signing.
- The `LodestarDriver` target builds only as an embed dependency of
  `LodestarIPad`; an iOS scheme cannot target `driverkit` directly.

## UI

- One destination means no navigation chrome. Reach for `NavigationSplitView` or
  `TabView` only when `AppRoute` grows a second case.
- All per-protocol colors and symbols come from `ProtocolStyle.swift`; never
  inline a protocol color. Empty states use `ContentUnavailableView`, never a
  blank screen.
- The relay is never a user-facing toggle. Show the text of a `ReflectorError`
  as it is; the core already suggests what helps.

## Background and Quit

- Do not "optimize" the silent rendering of `ReflectorAudioPlayer` away; it IS
  the keep-alive that `UIBackgroundModes: audio` stands for.
- `.inactive` never tears down: it fires for Notification Center pulls and call
  UI, where teardown would kill a live session. `SessionCoordinator` closes the
  radio when all windows are in the background and
  `ReflectorCoordinator.wantsLink` is false. Either can come last, so it checks
  when a window goes to the background and before the keep-alive ends
  (`ReflectorCoordinator.beforeRest`).
- Call `NSApplication.terminate` from the run loop, never from a task: no other
  task would run while AppKit waits for the reply. A run loop timer keeps the
  time limit of Quit for the same reason (`QuitDelegate`).

## Swift and tests

- Hand-written Swift uses Swift 6 idioms, although the generated bindings need
  `SWIFT_VERSION: "5.10"`.
- Switch over `ReflectorEvent` without a `default`, so that a new case does not
  compile before the app handles it.
- The reflector list comes from the host files in `crates/lodestar-core/data/`.
  Never hand-roll a list on the Swift side.
- Tests of the coordinators use `Tests/ReflectorStandIns.swift` and
  `Tests/RadioStandIns.swift`: no network, no radio, no audio device, no
  notification, and pauses that end when the test says so. Give every wait a
  limit (`collect`, `value(within:)`, `becomesTrue`).
- Prove an order by holding the earlier event back (`Gate`, `beforeEachPiece`).
  Sending many pieces finds a wrong order only by chance.
