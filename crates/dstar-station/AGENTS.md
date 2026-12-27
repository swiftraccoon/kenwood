# dstar-station

The Tokio shell over a link of `dstar-gateway` and a modem of `mmdvm`: it passes
calls on between them. It works with any MMDVM modem and knows no radio, port or
menu, and it prints nothing.

## Rules

- `calls.rs` decides what becomes of each part of a call. It has no I/O and
  reads no clock. `task.rs` carries that out and decides nothing about calls.
- `station.rs` is the handle, and everything that takes long is done by the
  caller of a method or by `Task::change`, never in the loop of the task: a
  session of `dstar-gateway` ends when its events are not read.
- A link belongs to the task as soon as it is made: when the caller of `link`
  has dropped the future by then, the task ends the link again. An attempt that
  has no answer yet is dropped, and the reflector gets no unlink for it.
- An event tells what the program did not do itself. What a call of the program
  has done is the result of that call.
- An event prints as a sentence with a full stop, an error as a part of one.
- What the radio gets as an answer to a command has 20 characters at most.
- The addresses of REF reflectors are those that `dstargateway.org` publishes.
  No other address is built in.
- Which module of a `DPlus` reflector a call belongs to is decided in
  `dstar-gateway-core`.

## Tests

- `src/calls/tests.rs` has the rules for calls. A new rule gets a case there.
- `tests/station` runs a whole station with a modem that is made up and a
  reflector of `dstar-gateway-server` on this computer. It uses `DExtra`,
  because a `DPlus` link logs in at a server on the Internet first.
- `tmd750-emu` runs a station with the firmware of a TM-D750.
