# ax25-codec

`#![no_std]` with `alloc`, no I/O, no clock. Leaf crate: no workspace path
dependencies. The layering rule is in the root `AGENTS.md` section `Workspace
boundaries`.

## Rules

- The mark that a digipeater has repeated a packet is on `RouteEntry`, never on
  `Ax25Address`.
- `DigipeaterPath` is the type that `aprs` takes in public signatures. Add
  entries with `try_push` and `try_insert`, not in a list of your own.
- The text form of a packet has one reader, `PacketText::parse`, and one writer,
  the `Display` of `Ax25Header`. Networks with other names than AX.25 addresses
  (APRS-IS) check the names that `PacketText` gives them.
- The crate reads the control fields of connected mode. Do not add the state
  machine of a connection.
- Material of third parties for checking the wire format stays out of the
  repository. Never cite it from committed content; keep such notes in
  `CLAUDE.local.md` as the root `AGENTS.md` section `Reference hierarchy` says.

## Tests

The test modules are inside of `#![no_std]`, so the conventions of the root
`AGENTS.md` section `Test code` need `core` and `alloc` paths:

- `type TestResult = Result<(), Box<dyn core::error::Error>>;`
- `use alloc::boxed::Box;` and `use alloc::vec;`, because there is no prelude
  for them.
- For proptest, copy `to_test_err` from the tests in `src/frame.rs`.
