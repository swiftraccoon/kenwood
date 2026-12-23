# azimuth-core

The Rust side of the app Azimuth, exposed to Swift through UniFFI. It depends on
`kenwood-thd75` directly, unlike `lodestar-core`, and works with firmware
`1.03.AZM` and automation ABI 3 only. The UniFFI gotchas are in
`lodestar-core/AGENTS.md`.

## Commands

- `./azimuth-core/scripts/build-xcframework.sh` runs from anywhere and writes
  `azimuth/AzimuthCore.xcframework` and `azimuth/Generated`. The targets that it
  needs are in the README.
- The script runs `src/bin/uniffi-bindgen.rs`, which builds only with
  `--features bindgen-cli`. A new dependency needs a `use <name> as _;` there.
- On macOS, `./lint.sh` (full, or with `-p azimuth-core`) also builds and tests
  the app; the steps are in `azimuth/AGENTS.md`.

## Rules

- The `///` comments of exported items become the documentation of the Swift
  interface. The fields of a `uniffi::Record` are public in Swift, also if they
  are private in Rust, so each needs a comment.
- One task owns the connection. APRS, IF-DSP and the dashboard exclude all other
  use of it. After APRS and the dashboard the firmware is checked again; after
  IF-DSP the radio's settings have to be restored first.
- The app offers to write Menu 650 because `RadioLinkCheck` found the D-STAR
  modem. So only the complete version of a TH-D75 counts as that, and nothing
  that the check sends changes a setting. What it sends is the business of
  `kenwood-thd75`.
- `apply_setting_changes` checks the whole batch before it sends anything, takes
  the number of the last read, and compares every affected page before the first
  write. It refuses Menu 650 and Menu 980, which need an operation of their own.
  It accepts the start-up picture, which `read_setting_values` leaves out unless
  it is named; the app shows that setting as read-only.
- Values are passed as they are stored. Only `decode_setting_display_value` and
  `encode_setting_display_value` convert, for records with the presentation
  `ScaledInteger`.
- Check a configuration that comes from Swift as a whole before a command is
  queued, and pass on the checked type.
- `ScreenLeaseId` and `SettingSnapshotId` are never 0 and never used twice. When
  the numbers are used up, the call fails. An APRS activity then has the number
  0 and is not kept.
- `IfDspProcessor` refuses a wrong block before it changes the filters or the
  counters.
- During IF capture the frequency changes with `UP` and `DW`, each step read
  back. `Radio::direct_tune` needs USB audio output and cannot be used then.
- The Bluetooth helper is the separately signed program `AzimuthBluetoothHelper`
  beside the app's executable (`bundled_bluetooth_helper_executable`), never
  `current_exe()`: a child of a sandboxed app may have only the entitlements
  sandbox and inherit.
- The lints differ from the workspace because of the code that UniFFI generates:
  no `unsafe_code` rule (no source file here has unsafe code), no
  `unused_qualifications`, and `missing_const_for_fn` allowed.
