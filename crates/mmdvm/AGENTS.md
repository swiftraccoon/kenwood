# mmdvm (tokio shell)

Runs a modem over a stream that the caller has opened, and receives and
transmits D-STAR with it. The codec is `mmdvm-core`. This crate opens no
connection, sends no CAT command and changes no radio; the model crates do that.

## Commands

```bash
cargo nextest run -p mmdvm --no-default-features --all-targets
cargo nextest run -p mmdvm --no-default-features --features runtime --all-targets   # likewise probe, dstar
```

## Rules

- Every feature set builds and tests alone (none, `runtime`, `probe`, `dstar`)
  in `./lint.sh` and Ubuntu CI. The `use <dep> as _;` lines in `src/lib.rs` are
  gated per feature set, so a new dependency or feature needs one in every set
  that leaves it unused. The integration tests require `runtime`, and `echo`
  requires `dstar`.
- Each public type has one path: the root of the crate, `dstar` or `probe`.
- Model crates import from `mmdvm` directly and never re-export it.
- The documentation is built with the default features and with all of them, so
  an item of `runtime` cannot link to one of `dstar` or `probe`.
- `probe` borrows a `kenwood_transport::Transport`, with the serial feature of
  that crate off, and starts no task. It refuses a status with an unknown mode,
  which `mmdvm-core` reads as `Idle`.
- The modem task asks for the status every 250 ms (`MMDVMHost/Modem.cpp:245`)
  and sends a D-STAR frame only when the modem has space for it.
- The task never waits for a reader of its events: the caller may be waiting for
  the answer to a request at that moment.
- `send_raw` refuses `SET_MODE` and `SET_CONFIG`, because the answers would be
  taken for those to `set_mode` and `configure_dstar`.
- After a failed write the task ends and the stream is lost, since no frame can
  follow a part of another one.
- `set_mode` and `configure_dstar` have one limit of 2 seconds for everything.
  After a timeout or a dropped future, a written change blocks the next one
  until the modem has answered it.
- `DstarConfiguration::th_d75_terminal` and `tm_d750_terminal` go only to a
  modem with version 1 and exactly the description `TH-D75 RTM1.00` or
  `TM-D750 RTM1.00`. Compare the bytes as they came; the parsed description has
  lost its padding. `mmdvm_v1` and `mmdvm_v2` never go to one of these radios.
- `shutdown` returns the stream with a `ShutdownSummary`. Its `dropped_frames`
  is `None` when the task was stopped, which never means that no frame was lost.
- The modem transmits only what the program sends. The echo of `dstar` also
  transmits, so it is off until a program calls `with_echo()`.
- Once the header of an echo is sent, its end follows in any case. `TxQueue`
  sees to that; `DstarModem` only hands the voice over. A new way to stop an
  echo goes through `TxQueue::cut_echo`.
- `DstarModem::next_event` returns `Ok(None)` when nothing came in time. The end
  of the stream is an error, for every later call too.
- Only D-STAR is transmitted here. The other modes have codecs in `mmdvm-core`
  and nothing in this crate.
