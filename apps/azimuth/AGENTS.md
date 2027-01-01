# Azimuth (iPadOS + native macOS app for the TH-D75)

Never run window-hosting GUI experiments unattended; the reason is in
`apps/lodestar/AGENTS.md` and applies to this app too.

## Dev loop

1. After editing Rust, run `./crates/azimuth-core/scripts/build-xcframework.sh`
   to regenerate `AzimuthCore.xcframework` and `Generated/` in `apps/azimuth/`.
2. After editing `project.yml` or adding a file, run
   `cd apps/azimuth && xcodegen generate`.
   `Azimuth.xcodeproj` is generated and gitignored; `iPad/Info.plist` and
   `macOS/Info.plist` are generated and tracked, and `./lint.sh` regenerates
   them with `--only-plists` and fails on a stale committed copy.
3. Tests, from `apps/azimuth/`:
   `xcodebuild test -project Azimuth.xcodeproj -scheme AzimuthMac -destination 'platform=macOS' -test-timeouts-enabled YES`.
   iPad build check:
   `xcodebuild build -project Azimuth.xcodeproj -scheme AzimuthIPad -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO`.
4. A physical iPad build needs `Signing.local.xcconfig` (copy
   `Signing.local.example.xcconfig`; gitignored) with a paid team. Every target
   with the template `TeamSigned` in `project.yml` takes it. USBDriverKit needs
   an M-series iPad and the radio; the Simulator covers UI, assistant, catalog
   and recorded-transport tests only.

## Rules

- macOS is sandboxed. The RFCOMM helper `AzimuthBluetoothHelper`
  (`macOS/BluetoothHelper/main.c`, which only calls `bt_helper_link_anchor()`)
  is copied beside the app executable and re-signed by a post-build script with
  exactly the sandbox and inherit entitlements before Xcode signs the app; any
  other entitlement on the helper breaks sandbox inheritance.
  `AzimuthBluetoothHelperPackagingTests` (in
  `Tests/AzimuthCoreIntegrationTests.swift`) checks the embedded signature and
  runs a no-radio echo through it.
- The DriverKit user-client selector ABI is append-only: v1 is 0 write, 1 read,
  2 armDoorbell, 3 status, 4 copyLog; v2 appends 5 setBaudRate (9600 or 115200).
  `Driver/AzimuthUserClient.iig` and
  `AzimuthUSBSelectorV1`/`AzimuthUSBSelectorV2` in
  `Shared/Transport/USBSerialLink.swift` must agree;
  `AzimuthUSBSelectorABITests` pins them.
- Radio identity is CAT `AE` on an accepted session, never a USB descriptor
  serial or a `/dev/cu.usbmodem*` name; USB discovery records the interface's
  nonzero IORegistry USB-device ancestor. IF capture opens only the CoreAudio
  input whose ancestor matches the CAT-qualified CDC interface, never the
  default input, a name match or a sole USB audio device.
- No Swift file speaks a protocol of the radio: every byte that goes to it comes
  from `azimuth-core`, also the question of what answers on a connection
  (`RadioLinkCheck`).
- One CAT/MCP owner is active at a time. Connecting never changes Menu 650: if
  the D-STAR modem answers, the user can choose the other interface or confirm a
  change of the menu.
- The D-STAR modem tells no serial number. Before Menus 985 and 650 change over
  USB for a radio that answered over Bluetooth, the serial number on USB has to
  be the one that a session at this Bluetooth address told, or the user has to
  confirm it.
- Only `AzimuthLiveRadioController.disconnect()` ends a connection that works.
  It lets a running change finish and tells what is left in the radio; a read of
  the memory ends after a page. Quit, the background and a swipe on the iPad
  reach it through `AzimuthSceneModel.finishWithRadio`. Any other end can leave
  the radio in programming mode, in KISS mode or with the values of IF-DSP.
- `endEarly()` cuts a change of the radio's memory off after a page. It is only
  for the last moment before an iPad stops the app: when the background time is
  over, and in the last second of `finishNow`. Quit and Disconnect wait for the
  whole change.
- What the radio has done is never denied. A call of the core that returns after
  the connection has ended still counts. Only `ControllerClosed` means that
  nothing was sent, and `EndedEarly` names the pages that were changed.
- Call `NSApplication.terminate` and `finishNow` from the run loop, never from a
  task: no other task runs in a run loop that a task started. A test of
  `finishNow` is therefore not `async`, and a timer keeps the limit of Quit.
- Tests of the controller and the model use `Tests/TestRadio.swift`: hold a call
  of the core or let it fail, and give every wait a limit (`waitFor`,
  `value(within:)`, `collect`).
- The on-device model proposes catalog setting identifiers and typed values
  only, never raw CAT bytes or memory offsets, and nothing reaches the radio
  until the operator accepts the validated diff.
- Hardware tests are opt-in by environment variable:
  `AZIMUTH_HARDWARE_IPAD_MMDVM_PROMPT=1`, `AZIMUTH_HARDWARE_BLUETOOTH_PRIMARY=1`
  and the destructive `AZIMUTH_HARDWARE_BLUETOOTH_RECOVERY=1`.
  `AZIMUTH_VERBOSE_USB_TRACE=1` enables packet-level tracing.
- `SWIFT_VERSION` is 5 with complete strict concurrency. A language-mode change
  requires regenerating the UniFFI bindings and checking both app targets.
