# tmd750-emu

- Keep the crate offline. Options, environment variables and files with settings
  belong to `tmd750-emu-cli`.
- Take the commands of `ex5240-head` from `tmd750-panel`, and the image types,
  addresses, file errors and hexadecimal text from `tmd750-fw`.
- The caller names the file of every input. Expect no directory and no file
  name.
- The default build has neither `mcu_emulator` nor `radio`, and no doctests of
  the README. After a change to one of them, run the tests and the doctests with
  `--features unicorn`.

## Replay and sessions

- A replay gives the same result every time. A request that is refused, a
  scheduled one too, leaves the waiting events and the position in the recording
  as they were.
- A test of two branches compares an unchanged branch first, then one that
  differs.
- Call `ReplayResponder::finish` at the end. It finds the exchanges that were
  left over.

## Images and processes

- Copy only the partitions that were asked for, and check their bytes again
  before they go into a fake root. Ignore other files in the work directory.
- Test a write that fails, the cleaning up after it, and the next try.
- A preview (`plan`, `render`) writes nothing to the disk.
- The option `-L` of `qemu-arm` isolates nothing. Test the `bwrap` runner on
  Linux with a harmless script in place of QEMU.
- `tests/panel_update.rs` lets the panel's own program install firmware 1.03,
  and says how to run it. Run it after a change to `panel_update`.
- Report a failed program, a timeout, lost output and an output pipe that is
  still open as four different things.

## The deck

- Keep offsets in the file, addresses in the memory of the main unit, and the
  state of the processor (ARM or Thumb) apart.
- Before you raise a limit for instructions, trace entries or pages, test the
  last value that it allows and the first one that it refuses.

## The emulated radio (`radio`)

- Emulate the hardware, not the firmware. Name a register as TI's public
  OMAP-L138 manuals do (SPRUH77 and SPRS586), and never use the address of a
  function or a variable of the firmware. The memory that the two processors
  share is their interface; `signal_processor.rs` alone knows its layout.
- A stand-in does what the main unit waits for or stores, and nothing more. It
  takes its time: the firmware behaves in another way when an answer is there at
  once, which hides faults that a real radio has.
- `radio/card.rs` gives the main unit every file as it is on the card, a damaged
  one too. Never add a check there: `tests/radio_firmware/card.rs` finds out
  what the main unit accepts.
- Unit tests run a made-up program (`test_image.rs`), so they need no firmware
  and run everywhere. Keep firmware bytes out of the repository.
- A `Storage` or a `MemoryCard` can hold callsigns and passwords, so never print
  one.
- `tests/radio_firmware` compares `kenwood-tmd750` with both versions of the
  firmware, and its `mod.rs` says how to run it. Run it after a change to
  `radio`, to a command, to a setting or to programming mode. When a test fails,
  find out whether the library, the firmware or the emulator causes it before
  you change what the test expects.
- `tests/radio_firmware/dstar.rs` runs a station of `dstar-station` with a
  reflector on 127.0.0.1. It uses no other address. The packets between them
  need real time, which the clock of a test does not follow: every test there
  runs in `in_time`, which also ends one that hangs.
