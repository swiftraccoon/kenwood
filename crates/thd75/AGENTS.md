# thd75 (kenwood-thd75)

Rules and traps for a change in this crate. What a user needs is in `README.md`
and in the rustdoc. `HARDWARE.md` says what ran on a radio.

The goal: safe for anyone to use, with every function of the TH-D75 in reach.

## Commands

```bash
THD75_KI4LAX_SPEC=/abs/path.json cargo test -p kenwood-thd75 --test spec_audit -- --ignored
cargo run -p kenwood-thd75 --example read_validation       # only reads
cargo run -p kenwood-thd75 --example if_tap_validation     # changes Band B and sets it back
cargo run -p kenwood-thd75 --example terminal_mode_validation -- --enter-via-usb PORT
```

- `spec_audit` compares the CAT tables with a JSON file that is not in the
  repository. With `--ignored` it fails if the variable is unset or the file is
  malformed.
- After a change in `radio/if_tap.rs` run `if_tap_validation` on a radio, and
  after a change in `radio/terminal_mode.rs` run `terminal_mode_validation`,
  which writes Menus 650 and 985. Both print `PASS` or `FAIL` and exit nonzero
  after a failure.
- `HARDWARE.md` lists all examples that test a radio.
- An example finds the radio by its USB IDs and takes a port as an argument.
  Never fall back to a fixed port name.
- An example that uses programming mode ends it after a signal with
  `until_signal` in `examples/common/mod.rs`. Until then it prints with
  `aprintln!`, because `println!` panics if the terminal is gone.
- Nothing compiles the files in `probes/`, because they are not cargo targets.
  Move one to `examples/` before you use it.
- A test in `tests/` that calls an API behind a feature needs a `[[test]]` entry
  with `required-features`. Without the feature, cargo skips it silently.
- Text that is always built must not link to an item behind the feature `dstar`:
  write its name in backticks. The documentation gate builds only the default
  features and `--all-features`, so check with `cargo doc -p kenwood-thd75
  --no-deps --no-default-features`.

## Names

- `get_*` is one CAT command with its reply. `cached_*` does no I/O. `read_*`
  and `write_*` take many exchanges.
- `enter_*` switches the radio to another mode. `into_*` converts a value
  without I/O.
- `Settings` are values in the radio. `Config` is a choice of the host or a
  configuration file. `Stored*` comes from the memory image, `Cat*` from a CAT
  reply.
- `new` returns a `Result` if its input can be out of range. A constructor or
  accessor with a unit names it, such as `from_khz`. `as_raw` returns the number
  that the radio uses.
- `Default` is an empty, disabled or neutral value. A factory setting is called
  `factory_default`, and takes the region, band or unit as an argument if it
  depends on one.
- Names in Rust say `Dstar`; text says D-STAR.

## Layers

- `types/` and `protocol/` have no async code and no I/O. `transport/` and
  `radio/` have both.
- Import a type from the crate that defines it. No module passes on a type of
  another workspace crate.
- What is special about the Bluetooth of this radio (device name, channel 2,
  retries) belongs to `transport/bluetooth.rs`, not to `kenwood-transport`.
- `screen/vision.rs` calls macOS Vision. It is the reason why this crate has
  `unsafe_code = "deny"` instead of `forbid`. Only macOS compiles it, so a build
  on Linux does not check it.
- `modem()` of `DstarGateway` returns a shared reference. With a mutable one, a
  caller could swap the modems of two radios.
- `KissSession` sends every frame as the caller made it. Try it on a radio
  before you add a special case. Queue, time limit and received data belong to
  `kiss-link`, which both radio libraries use.
- Every second `C0` ends a frame for the radio, also across two KISS modes. So
  `radio/kiss.rs` ends KISS mode with one `C0 FF C0`, asks with `TN`, and sends
  `C0 C0 FF C0` only when no answer comes. Never send a `C0` too many.
- `TN mode,band` writes `band` to Menu 506. So whoever changes the band of the
  TNC puts the old one back. A refusal of it is no error: `N` means that the
  band is in DV or DR mode.
- `KissLink` keeps a write that was dropped, so it owns its connection
  (`T: 'static`).

## Types and errors

- Dependencies stay at the minimum that works, ideally none beyond the shared
  workspace crates; see `Standard` in the root `AGENTS.md`.
- Refuse an invalid value when it is made, not when it is sent. Public
  parameters are checked types, never a raw `u8`. A value out of range from the
  radio is a parse error.
- Every `TryFrom<u8>` of a setting returns `ValidationError`. A new range error
  uses `SettingOutOfRange`, `IntegerOutOfRange`, `InvalidTextByte` or
  `TextLengthOutOfRange`. Never add a tuple variant.
- `Error::CommandRejected` and `Error::NotAvailableInCurrentMode` name the
  command that the radio refused. A check before the command gets its own
  variant, never an invented refusal.

## CAT commands

Names that mislead:

| Command | Meaning | Not |
| --- | --- | --- |
| `DW` | one step down, the counterpart of `UP` | dual watch |
| `BL` | battery level, read only | backlight |
| `LC` | backlight | key lock, which has no known command |
| `SH` | width of the receive filter, per mode | shift |
| `BE` | sends an APRS beacon | beep |
| `SR` | way to resume a scan | reset |
| `FS`, `SF` | fine step, step size of a band | each other |
| `DC`, `DS` | the six own callsigns of Menu 610, the one in use | the destination of a call, which is in `FO` |
| `N`, `?` | not available in this mode, unknown command | each other |

- `FO` has 21 fields and `ME` has 23. Counted from 0, `ME` adds the split flag
  as field 13 and the scan lockout as field 22, so its shift is field 14.
- Field 19 of `ME` is the URCALL of the channel. The name of a channel is only
  in the memory image.
- There is one set of numbers for the modes: `MD`, `FO`, `ME` and the memory
  image have 2 for AM and 6 for NFM. Only the records differ: `CatChannelRecord`
  for `FO`, `CatMemoryChannelRecord` for `ME`, `StoredChannel` for an image.
- `MS` counts the GPS as 0 and the saved positions from 1. The memory image
  counts the saved positions from 0 and the GPS as 5.
- `ToneCode` (0 to 50) is a tone that the radio sends; 50 is the 1750 Hz burst.
  `CtcssCode` (0 to 49) is a tone that opens the squelch.
- Never poll `SM` or `BY`: on Band B the radio then reports signals that are not
  there. Wait for a `BY` report and read `SM` once.
- `1.03.AZM` uses `GM` and `GW` for other functions. A new command with one of
  these names needs a check of `FirmwareProfile` first.

## Generated files

- `src/memory/menu_fields.rs` and `data/mcp_d75_menu_schema.json` come from
  `mcp-d75-extract`. Never edit them. Its `AGENTS.md` has the command; run it
  again with `--check` afterwards.

## On a radio

- Never send a CAT command before you know what the firmware does with it. If
  something is unknown, find it out; do not guess and go on.
- These commands act: `TX` and `BE` transmit, and `PT 1` to `PT 3` can. `GM 1`
  restarts a radio with the firmware 1.03 as a GPS receiver. `0M PROGRAM` stops
  all other commands. `UP`, `DW`, `MR`, `BC` and `VM` change what is received.
  `CS` changes the callsign that APRS sends, `MS` the position. `BS` selects the
  antenna input, `LC` the backlight.
- Never change the speed or the first bytes of programming mode without a test
  on a radio. At 57600 baud a radio crashed.
- Send the exit byte `E` only after a complete exchange. If the state of an
  exchange is unknown, close the port instead.
- Never build an `FO`, `FQ` or `ME` write by hand, not in a test setup either.
  Use `direct_tune`, which stays within a checked range.
- After a test that tunes or changes a mode, compare the complete memory images.
  Such a command can also change a saved mode; see `Radio::set_operating_mode`
  and `HARDWARE.md`.
- Send one `UP` or `DW` at a time and read the frequency back. Of two that
  follow within 5 ms, the radio takes one.
- Before a change of channels, compare the complete pages of the flags, records
  and names. Clear the flag of a deleted channel first and set the flag of a new
  one last. After an interruption, read all these pages again before you decide
  about a rollback.
- For a test of the D-STAR modem without a transmission, keep CAT on USB and set
  Menu 985 to `Bluetooth`. Leave the echo off, and check after
  `SET_CONFIG` and after `SET_MODE` that the radio does not transmit.
- Do not test the reception of packets while the radio charges over USB: this
  weakens the reception on 2 m.
- Only one program can use the Bluetooth connection of the radio. Close
  `thd75-tui` before a test, and close a transport before you open another. If
  it does not open, an earlier one still holds it: do not restart the Bluetooth
  services of macOS, and do not add a pause.
- Never automate the confirmation of a passkey.

## Tests

- `MockTransport` expects the commands in order. `assert_complete()` and
  `assert_reopen_script_complete()` then show that nothing was left out.
- A test that uses Bluetooth is an example, never a `#[test]`, so that nobody
  runs it by accident.
- Never put real positions into code or test data.
