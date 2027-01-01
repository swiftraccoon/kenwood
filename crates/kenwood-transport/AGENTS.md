# kenwood-transport

Async byte connections for both radio libraries, their REPLs and TUI, `mmdvm`
and `azimuth-core`. The crate owns connections and never the policy of a radio:
no model names, VID/PIDs, line presets, readiness checks, retries or mode
commands. Those belong to the transport wrapper of each model crate.

## Commands

The default feature is `serial`. `native-bluetooth` needs a run of its own; on
macOS, that tests the helper without a radio.

```bash
cargo nextest run -p kenwood-transport
cargo nextest run -p kenwood-transport --no-default-features --features native-bluetooth
```

## Rules

- `Transport::read` loses no byte when its future is dropped. `StreamAdapter`
  drops a waiting read for each write, so a backend that loses bytes then
  corrupts every stream.
- A finished write means what the documentation of its type says, and nothing
  more. Never describe it as delivery, or as a command that was accepted.
- A write never flushes a serial port: on macOS and Linux that blocks the thread
  until the device has taken everything, so no time limit works. `close` flushes
  in a thread of its own, because macOS throws away what is left when a port is
  closed.
- `Lent` passes every method of `Transport` on. Add a new method there, too, or
  its default hides the one of the connection.
- Unsafe code is only in the macOS module `inner` of `src/bluetooth.rs`, for the
  C interface of the shim. `lint.sh` checks that path, so unsafe code anywhere
  else fails, in `src/bluetooth/types.rs` too. Every block has a `SAFETY`
  comment.
- The helper is the executable of the consumer. With `native-bluetooth`,
  `build.rs` compiles `src/bluetooth_mac.m`, and its constructor takes over a
  process that was started with `KENWOOD_BT_HELPER_PROCESS_V2`, before the Rust
  `main`. Consumers call nothing.
- Every place that starts the helper calls `bt_helper_link_anchor()`. Without a
  reference from Rust, the linker can leave out the constructor, and the child
  then runs the `main` of the consumer.
- `src/bluetooth_startup_tests.m`, `src/bluetooth_link_tests.m` and
  `src/bluetooth_open_failure_tests.m` are included into the shim and run in the
  helper under `KENWOOD_BT_HELPER_TEST_MODE`. They never call `IOBluetooth`.
- An opening gets no callback on macOS when the link is lost or the device does
  not answer: only `isConnected` tells. So every wait of an opening looks at it,
  too. macOS does not confirm the closing of a channel that was not open yet
  then, so the shim takes one on a lost link for closed.
- Check Bluetooth on macOS and on Linux; the two backends share only the types
  of `src/bluetooth/types.rs`. Other platforms compile these types alone, and so
  does every build without `native-bluetooth`: a model crate names a paired
  radio with them on every platform.
- How to script a `MockTransport` is in the root `AGENTS.md`, section
  `Test code`.
