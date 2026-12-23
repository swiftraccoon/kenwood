# lodestar-core

The Rust side of the app Lodestar, exposed to Swift through UniFFI. It does
**not** depend on `kenwood-thd75`: what it states about the radio is a copy.
Keep it that way. Only the tests use `kenwood-thd75`, to compare the two.

## Commands

- `./lodestar-core/scripts/build-xcframework.sh` runs from anywhere and writes
  `lodestar/LodestarKit.xcframework` and `lodestar/Generated`. The targets that
  it needs are in the README. The library has parts for iPad, simulator and Mac,
  and **none for Mac Catalyst**, which has no `IOBluetoothDevice`.
- The script runs `src/bin/uniffi-bindgen.rs`, so the generator always has the
  version of the `uniffi` dependency. A new dependency needs a
  `use <name> as _;` there.
- On macOS, `./lint.sh` (full, or with `-p lodestar-core`) also builds and tests
  the app.
- Nothing compiles the Swift examples of the README. After a change to them, or
  to an item that they use, check them in a file of their own:

  ```bash
  cargo build -p lodestar-core
  cargo run -p lodestar-core --bin uniffi-bindgen -- generate --language swift \
      --library target/debug/liblodestar_core.a --out-dir OUT
  swiftc -typecheck -Xcc -fmodule-map-file=OUT/LodestarCoreFFI.modulemap \
      -I OUT OUT/LodestarCore.swift EXAMPLES.swift
  ```

## Interface for Swift

- The `///` comments of exported items become the documentation that Xcode
  shows. Write no links and no Rust examples there; those stand in the texts of
  the modules. The fields of a `uniffi::Record` are public in Swift, also if
  they are private in Rust, so each needs a comment.
- An item of `lodestar.udl` has its text there and in Rust. Keep both the same.
- A new case of `ReflectorEvent`, `DisconnectCause` or `VoiceEndCause` breaks a
  `switch` of the app; change both in one commit. What has no case of its own
  becomes `Unknown`, never the end of a link.
- Each session reports `Connected` first, and one `Disconnected` and `Ended` at
  its end, whatever ends the link. The app relies on that.
- The app shows the text in a `ReflectorError` to a person. It says what helps,
  such as a reflector that needs no login.
- Stream numbers and frame places come in as `VoiceStreamId` and
  `VoiceSequence`, which refuse a wrong number before anything is queued.
- The command bytes of MMDVM stand in `mmdvm-core` only. Swift gets a
  `RadioFrame`, and whole frames for the radio from the `mmdvm_` functions.
- Only `McpPage::write_command` makes a command that writes. It refuses the
  pages with the calibration of the radio.
- The lists in `data/` are read, checked and merged by
  `dstar_gateway_core::hosts`, not here.

## Copy of the TH-D75 protocol

- `cat.rs` and `mcp.rs` repeat what `kenwood-thd75` states: the queries `ID` and
  `FV`, the accepted model and firmware versions, the commands, replies and page
  frames of the programming mode, the last writable page, and the offsets and
  values of Menus 985 and 650. `thd75_agreement.rs` compares all of it. A value
  that is added here is added there in the same commit.
- When the comparison fails, correct the crate that is wrong, never the test.
  The menu registry of `kenwood-thd75` is generated; an offset there is right.
- Swift takes these values from the exported functions and states none of them.
  Its tests write the bytes out.
- The waits of `McpSession.swift` (5 ms before the entry command, 50 ms after
  its reply, 10 ms after a page command) are its own. No test compares them with
  those of `kenwood-thd75`.

## UniFFI gotchas (single owner for the workspace)

- A crate with both a UDL file and `#[uniffi::export]` needs
  `uniffi-bindgen generate --library <path/to/lib.a>`. With the UDL file as the
  input, the Swift code lacks every item of the macros, without a message.
- The generator finds `uniffi.toml` of the crate through the feature
  `cargo-metadata`. Its argument `--config` is for a global configuration.
- `uniffi::export(async_runtime = "tokio")` needs the feature `tokio` of
  `uniffi`. Async methods of a `uniffi::Object` take `self: Arc<Self>`.
- Bytes are `Data` in Swift, but `[UInt8]` in a function of the UDL file.
- An argument that a custom type refuses is thrown in Swift as an internal error
  of the bindings, which has no public type, not as the error of the function.
- Cancelling a Swift task does not stop a Rust future. It runs to its end.

## Lints

- They differ from the workspace because of the code that UniFFI generates: no
  `unsafe_code` rule (each module here forbids unsafe code itself), no
  `unused_qualifications`, and `missing_const_for_fn` allowed.
- Keep the generated code in its private module, whose `#[expect]` covers the
  large constant arrays, and export its items at the crate root.
- An exported function that only reads a `Vec` or a record carries
  `#[expect(clippy::needless_pass_by_value)]`; UniFFI passes both by value.
