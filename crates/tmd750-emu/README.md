# tmd750-emu

Runs the firmware of the Kenwood TM-D750's main unit on a computer, so that a
program for the radio can be tried without a radio. The crate also plays
recordings of a serial line back, and runs programs of the operation panel in
QEMU.

You bring the firmware: the crate contains none. The program
[`tmd750-emu-cli`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu-cli)
does the same from the command line.

## Start

```toml
[dependencies]
kenwood-tmd750 = { git = "https://github.com/swiftraccoon/kenwood" }
tmd750-emu = { git = "https://github.com/swiftraccoon/kenwood", features = ["unicorn"] }
tmd750-fw = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt"] }
```

A release of firmware 1.02 is one file, raw or gzip-compressed, and the deck
image in it is the firmware of the main unit. This program switches a radio on
with that image. Then it turns the setting Beep off and keeps what the radio has
stored:

```rust,no_run
use kenwood_tmd750::{Setting, TmD750};
use tmd750_emu::radio::{EmulatedRadio, Port};
use tmd750_fw::release::{FirmwareFile, Part};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let image = FirmwareFile::open("release.bin")?.read_part(Part::Deck)?;
    let emulated = EmulatedRadio::power_on(&image)?;
    // The ports appear when the radio has started.
    drop(emulated.connect(Port::PanelUsb).await?);

    let mut radio = TmD750::find_with(emulated.host())?;
    let report = radio
        .change_settings("before.d750", [Setting::Beep.to("Off")?])
        .await?;
    println!("{report}");

    let storage = emulated.power_off()?;
    std::fs::write("storage.bin", storage.to_bytes())?;
    Ok(())
}
```

Start it with `cargo run --release`: without `--release` the radio is much
slower.

The feature `unicorn` links the static library of Unicorn 2 if `pkg-config`
finds it. Otherwise it builds the library, which takes `cmake`, a C and C++
compiler, and `make` or `ninja` (`ninja` for MSVC). On `AArch64` and x86-64
GNU/Linux, the feature also links GCC's `libatomic`. The rest of the crate
works without this feature.

## What the radio is made of

| Part | In the emulator |
| --- | --- |
| Main unit | its own program, unchanged, on an emulated processor with timers, interrupts, serial ports and flash memory |
| Operation panel | a stand-in with a clock, start-up pictures, a tuning dial, volume and squelch knobs, some of the keys, a slot for a memory card, a GPS receiver, a USB port and Bluetooth |
| Radio-frequency board | a stand-in that reports every transmit frequency as locked, keeps on which band and frequency the radio transmits, and gives a received D-STAR call a strong signal without noise |
| Signal processor | a stand-in that takes every command, carries packets and D-STAR calls with data, gives silence as the voice of a D-STAR call, and plays one from a computer without a sound |
| Sound, display, USB port and card slot of the main unit, other signals | nothing |

An answer therefore shows what the program of the main unit does, not what a
radio does with its other parts.

- `EmulatedRadio::power_on` gives a factory-new radio. `power_on_with` goes on
  with the `Storage` of an earlier one: its settings, memory channels, lists and
  start-up pictures. A storage can hold callsigns and passwords.
- `connect` opens the USB port or the Bluetooth port. Everything in
  `kenwood-tmd750` that talks to a radio can use the connection.
- `host` is a computer with this radio, for the calls of `TmD750`.
  `TmD750::find_with` finds the USB port, and `TmD750::with_host` takes an
  `Endpoint::Bluetooth`.
- `receive_packet`, `receive_data_call` and `receive_gps_sentence` give the
  radio something to receive. `take_sent_packets` and `take_sent_calls` return
  what it has sent, and `take_transmissions` on which band and frequency. The
  radio forgets all three when it starts again. `is_transmitting` says whether
  it transmits now.
- `insert_card` puts a `MemoryCard` with files into the slot of the panel, and
  `card` shows what the radio has written there. With `hold_key` a program opens
  the menu, and imports and exports files as a user does.
- `add_fault` loses, damages or delays a message between a computer and the
  main unit, and `set_erase_time` slows the flash memory down, to try what a
  program does then.
- Time follows the clock of Tokio. In a test with a paused clock, a session
  takes only its computing time and goes the same way every time.

## Play a recording back

A recording is a text file with one exchange in a line, its bytes as hexadecimal
digits. `CaptureLog` reads and writes it:

```text
{"request_hex": "49440d", "response_hex": "494420544d2d443735300d"}
```

`ReplayResponder` gives the answers from it:

```rust,no_run
use std::path::Path;
use tmd750_emu::{CaptureLog, ReplayResponder};

let recording = CaptureLog::read_from_file(Path::new("session.jsonl"))?;
let mut radio = ReplayResponder::new(&recording)?;
// An error here means that the recording has another request at this place.
let answer = radio.respond_match(b"ID\r")?.response();
println!("{}", String::from_utf8_lossy(answer));
// An error here means that the recording goes on.
radio.finish()?;
# Ok::<(), tmd750_emu::EmuError>(())
```

`session::VirtualRadio` adds a clock with events, a trace, and checkpoints that
can be saved. `session::compare_scripted` takes the same steps in two of them
and finds the first difference.

## Run a program of the operation panel

The operation panel is a Linux system. `HeadRunPlan` starts its main program in
`qemu-arm`, with empty files in place of the devices, and scripts in place of
the commands that it calls. The scripts write each call to a log. On Linux,
`bwrap` keeps the program from your files:

```rust,no_run
use tmd750_emu::{HeadOptions, HeadRunPlan, RunnerKind};

let plan = HeadRunPlan::prepare(&HeadOptions {
    runner: RunnerKind::Bwrap,
    qemu: "/usr/bin/qemu-arm-static".into(),
    // The files of the root filesystem. `rootfs::Inventory` of `tmd750-fw` and
    // `tmd750-fw-cli files` take them out of a release.
    sysroot: "rootfs".into(),
    root: "work/root".into(),
    ..HeadOptions::default()
})?;
println!("{}", plan.execute()?.stdout);
# Ok::<(), tmd750_emu::EmuError>(())
```

On Windows, `HeadRunPlan::prepare` creates a copy for inspection. In the
local `sys` directory, `%3A` represents a colon and `%25` a percent sign.
The plan keeps the original Linux device names.

## More

| Task | Start with |
| --- | --- |
| Boot a Linux kernel with the root filesystem in QEMU | `FullSystemPlan` |
| Copy partitions of the radio for an experiment | `EmmcHarness`, `PreparedExperiment` |
| Ask the panel's program for an update as the main unit does | `panel_update::MainUnit` |
| Answer the commands of the panel's server `ex5240-head` | `FakeHeadServer` |
| Run one function of the main unit's program | `mcu_emulator::DeckEmulator`, with `unicorn` |

## Test a deck image

Name a file for each firmware. Both can be raw or gzip-compressed, and the tests
check the version in the header before they start the emulated radio.

```sh
export TMD750_V102_RELEASE=release.bin TMD750_V103_DECK=deck.bin
cargo test --release -p tmd750-emu --features unicorn \
    --test 'radio_firmware_*' --no-fail-fast -- --ignored
```

For one version, name `radio_firmware_v102` or `radio_firmware_v103`.

The ports appear after at least four simulated seconds, once the panel
has sent any pending startup reports. The tests read the initial volume
and squelch as soon as the port appears.

## Limits

- The deck tests compare `kenwood-tmd750` with firmware 1.02 and 1.03 for
  commands, every setting in every profile, memory channels, lists, start-up
  pictures, packets, D-STAR data, GPS sentences, resets, programming mode, and
  the files that the radio imports from a memory card and exports to it. They
  pass calls on between the radio and a reflector on the same computer with
  `dstar-station`.
- One test installs firmware 1.03 with the panel's program, boots v1.03 with
  pristine `/etc`, applies the p19 upper tree after systemd starts, and checks
  that the WLAN restart starts Dropbear and accepts an SSH key.
- The API is experimental.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
