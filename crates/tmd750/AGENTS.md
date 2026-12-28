# tmd750 (kenwood-tmd750)

What the radio does is in the rustdoc, at the item that deals with it. This
file has the rules for changing the crate.

## Where things belong

- No dependency on `kenwood-thd75`, direct or transitive, and no re-export of a
  type of a shared crate: `tests/seam.rs` rejects both. The schema types
  (`FieldCodec`, `FieldValue`, `Endian` and others) come from `kenwood-schema`.
- `src/transport.rs` finds the USB ports, `transport/endpoint.rs` says where the
  radio is reached, and `transport/port.rs` opens it with 9600 baud, RTS/CTS,
  DTR and RTS on. The I/O itself belongs to `kenwood-transport`.
- `kenwood-card` reads and writes the files of the microSD card, except `.d750`
  and the GPS log. `memory::card` only turns stored records into its rows and
  back.
- `mcp-d75-extract` generates `src/memory/menu_fields.rs` and
  `data/mcp_d750_menu_schema.json`: never edit them. The words of the registry
  are in `crates/mcp-d75-extract/src/rustgen.rs`, the command is in that crate's
  `AGENTS.md`, and `tests/registry_agreement.rs` compares the two files.
- Describe addresses and framing as what Kenwood's program transfers, never with
  a decompiled name.
- The root of the crate has only the types that a program begins with: those
  that the README and the examples start from. Every other type has one path, in
  the module of its subject.
- A new dependency also goes into `examples/unused/mod.rs`.

## Commands

- Every command goes through `Radio::command`, `query` or `apply`, and every
  wait for a reply through `reply_line`, which keeps what the radio sends by
  itself. `radio/exchange.rs` says why an `ID` or a `TY` follows an uncertain
  answer.
- A new `Command` needs its answer in `is_write`, `sets_a_value`,
  `can_silence_the_port` and `needs_a_band_at_rest`. They decide whether it is
  sent again when its answer is lost or unclear, and whether it waits until
  nobody tunes the radio.
- A method that sets something goes through `apply`: it checks the radio, wants
  the exact echo and reads the value back.
- To learn the values of a setting, write each one and see the next one refused.
  The type's documentation marks a label that the radio did not confirm.
- Four commands silence the radio at every port when they come while someone
  tunes it: `TX`, `TN 1`, an `RA` that switches the attenuator and an `ME` that
  erases a channel. A method that checks something before one of them calls
  `ready_at_rest` first, so that little time passes in between.
- WX Alert (Menu 107) and Priority Scan (Menu 134) tune band B again and again,
  with the same effect. `FQ` does not show it, and no command says that one of
  them is on. With band A as the control band the radio takes all four, except
  an `RA` for band B. While it stays on a busy priority channel, it answers `N`
  to every change but `AG`, `SQ`, `GP`, `TX` and `RX`.
- Every `ME` that changes a channel goes through `change_channel` or
  `require_bands_follow`. One for a channel that a hidden band is on, or with a
  frequency that the band on it does not receive, silences the radio as well.
- A reading never costs the connection: `await_answer` keeps it ready after a
  whole line with an unknown value.
- A locked radio acknowledges `UP` and `DW` and stays where it is while the
  Frequency Lock of Menu 960 is on. `Error::StepNotApplied` names the lock. In
  DR mode a step returns `Ok`.
- Commands that transmit are in `radio/transmit.rs` only, and `TN 2` is in
  `radio/kiss.rs` only. `Radio::key` never sends `TX` for a PTT band that single
  band display hides, because the radio is silent afterwards.
- Every connection of `TmD750` begins with `identify_or_end_kiss`.
  `Radio::identify` never ends KISS mode, because its port can belong to another
  device.
- Never send `AG` writes in a tight loop: some hundred within three seconds
  stopped a radio until both USB ports came back. Only a reading may follow an
  `AG` write, because the radio carries out the next command twice.
- Never send `SR 1`, `SR 2`, `US` or `0G` to a radio in a test.

## Time

- A type that wraps a `Transport` forwards `uses_bluetooth` and
  `uses_usb_serial`. `Radio::new` takes the time for the first reply from that.
- After programming mode, a first reply over Bluetooth gets the time of
  `bluetooth_first_reply_timeout_after_exit` through
  `Radio::set_next_reply_timeout`, never a longer regular time.
- `RX` after a transmission in DV or DR is answered after 4 to 7 seconds.
  `RELEASE_TIMEOUT` is 8 seconds for that, so nothing around it may give up
  earlier.

## Programming mode

- `Identity::is_write_target` alone decides whether the crate writes.
  `WRITE_TARGETS` has firmware 1.02 and 1.03 of type `K,2,1`. The registry's
  `MCP_D750_PROGRAM_VERSION` names Kenwood's program, not a firmware, and what
  works offline takes no firmware version.
- Every write goes through `McpSession::compare_exchange_admitted`, in halves of
  a page that `PageReplacement` has checked.
- Nothing checks a request on its way from the panel to the main unit. One
  changed byte can turn a read into a write or send a write elsewhere, and has
  to end in `McpError::DamagedRequest`. So never send a fill, compare every page
  after a write, and look at what a wrong byte says about the others
  (`holds_lone_acks`, `is_outside`).
- The radio gives up programming mode after `SESSION_IDLE_LIMIT` without a
  request. It then answers nothing until it is turned off and on, or starts
  again by itself after `SESSION_RESTART_TIME`. So whatever can take long
  between two requests, planning included, runs off the thread in
  `McpSession::keep_alive_while`, and every way to write calls `confirm_alive`
  before it notes a page as possibly written.
- The first byte of each profile is the key lock. Never write another value than
  0 or 1 there: with one in PM Off the radio resets PM 1 to PM 5 at its next
  start. Kenwood's program does not transfer this byte, so
  `Configuration::from_d750` takes the fill of a file as Off.
- After `McpError::RecoveryRequired` never begin another session to get over it.
- `McpSession::exit` ends the session and nothing else: no change of speed, no
  new connection, no command. It repeats the exit only for a radio that answers
  a lone ACK with NAK.
- A page in `McpJournal::possibly_written` that is not in `verified` holds its
  old bytes, its new ones, or half of each. Only `TmD750::run_terminal` takes a
  change back by itself.
- `Radio::probe_mcp` sends no command after its exit, so its best result is
  `McpProbeOutcome::AwaitingCatVerification`.
- `BytePatch`, `PagePatch`, `D750Header` and `D750File` have private fields and
  are checked when they are made. `PatchPlanner::set` checks a whole assignment
  first, so that a refused one changes nothing.

## Settings, lists and `TmD750`

- `settings::Setting` is the one list of settings, with a row for each in
  `src/settings/catalog.rs`, and `settings::Menu` the one list of menu numbers.
  A field of the registry without a row fails
  `every_registered_field_belongs_to_one_setting`. The doc lines of a row are
  also `Setting::description`: plain text, without markup.
- A value with which the radio transmits without PTT, calls for help or leaves
  the computer has `needs allow_transmit` or `needs allow_disconnect` in its
  row, and a text that the operation panel puts into a command line
  `needs allow_shell_commands`. Everything reads that mark, so never list such
  values elsewhere. It also holds for undoing: `TX Inhibit` On goes back to Off
  only with `Change::allow_transmit`.
- A permission belongs to a `Change`, and `Configuration` keeps it for
  `TmD750::change_memory`. A restore has none and leaves such a value out.
- A setting with a command (`src/settings/command.rs`) uses the stored form of
  its value there too, so that both ways show the same.
- `memory::Configuration` is the one type for what was read. A list reads from
  it, stores into it and never handles pages. Only
  `Configuration::replacements` works out what to write.
- `D750File::from_configuration` is the one place that fills bytes that were not
  read. To change a file, use `Configuration::from_d750` and
  `Configuration::store`, which leave the other bytes alone.
- `TmD750` has one call for each task, with a backup in a new file before the
  first write and an error that says whether anything was written. All calls
  that need programming mode run on `radio::session::read_then_write`, the only
  engine. What a caller gives to `on_progress` runs on a thread of its own, so
  it may block.
- `status::LiveStatus` spawns no task and reads only while `next` is awaited.
  The reading under way stays in the struct, so `next` can be dropped. A new
  value needs a field, an `Item`, a row in `status_events!` and a reply in
  `status::fixture::READINGS`. A command with an `E` or an `F`, or one that
  begins with `R`, can end a programming session at another port: list its
  `Item` in `can_end_a_transfer`, so that it goes out only right after an
  answer.
- An error type of `settings` or `tm_d750` gets its `Debug` from
  `debug_is_message!`, so that a `main` that returns it prints the message.

## Waiting for a radio that starts again

- Nothing connects again by itself. `transport::reenumeration` sorts ports and
  opens none. `radio::readiness` and `radio::session` open and close connections
  only through the `ControlHost`.
- The panel's port goes away once more after the first answer, and a session
  that begins then fails with `ENXIO`. So begin one there only after
  `await_settled`.
- Two radios have the same USB ids. While a radio is away, look for its port
  only in what `OtherRadios::leave_out` returns, and compare the answer to `AE`
  with the one from before. A new wait in `TmD750` takes an `OwnPorts` as its
  host for that.

## Tests

```bash
cargo clippy -p kenwood-tmd750 --all-targets --features bluetooth -- -D warnings
TMD750_PORT=<port> cargo test -p kenwood-tmd750 --test hardware -- --ignored --nocapture reading   # changes nothing
```

- Lint and test with and without `--features bluetooth`.
- `tests/hardware/main.rs` says how to run the tests that change the radio and
  put it back. After a change to a command, a setting or programming mode, also
  run `radio_firmware` in `tmd750-emu`, which compares this crate with the
  firmware. Both use the checks in `tests/checks`, so write a new check there.
- A test on a radio transmits only in `tests/hardware/transmitting.rs`: FM
  simplex, low power, a clear channel and at most 0.3 seconds. Set the beacon
  method to Manual before APRS mode, and compare backups from before and after.
- The radio goes back to its volume knobs by itself (`Radio::set_volume` says
  when). A check that compares volumes also accepts `volumes_at_the_knobs`.
- A setting without a command is proven by two backups that differ in its bytes
  only, and then in none.
- A session sends the header and the data of a write in one `write()`, so script
  them as one frame of `MockTransport`. `transport::fixture::Rfcomm` makes a
  connection over Bluetooth of it.
- Fixture pages beside `menu_regions()` must not overlap them:
  `Configuration::from_pages` returns `PageOverlap`.
