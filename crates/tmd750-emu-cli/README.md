# tmd750-emu-cli

Runs the firmware of the Kenwood TM-D750's main unit on a computer: an emulated
radio answers CAT commands, and no real one is needed. The program also runs a
program of the operation panel in QEMU, and compares recordings of a serial
line.

## Start

You bring the firmware file; none comes with the program. In a copy of
[this repository](https://github.com/swiftraccoon/kenwood) and with
[Rust](https://www.rust-lang.org/tools/install), `cmake` and a C and C++
compiler installed, name a release of firmware 1.02, raw or gzip-compressed:

```sh
cargo run --release -p tmd750-emu-cli --features unicorn -- \
  radio --firmware release.bin ID FV "SQ 0,5"
```

Each command is printed with the answer of the firmware:

```text
ID: ID TM-D750
FV: FV 1.02
SQ 0,5: SQ 0,5
```

`cargo build --release -p tmd750-emu-cli --features unicorn` makes the program
`target/release/tmd750-emu-cli`, which runs without `cargo`. The rest of this
page writes `tmd750-emu-cli` for it.

`radio` and `mcu-run` need the feature `unicorn`, and only this feature needs
`cmake` and the compiler. The README of
[`tmd750-emu`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu)
says what else it takes on some systems. Without `--release`, a radio is much
slower.

## Commands

| Command | What it does |
| --- | --- |
| `radio` | Switches on an emulated radio and sends it CAT commands |
| `mcu-run` | Runs a piece of the main unit's program and prints what it did |
| `variables` | Shows which files, keys and mask are set |
| `head-plan` | Prints or runs the QEMU command for the operation panel's main program |
| `full-system-plan` | Prints or runs the QEMU command that boots a Linux kernel |
| `compare` | Compares the replies in two recordings of a serial line |

`tmd750-emu-cli COMMAND --help` explains one command with its files and options.

[`tmd750-fw-cli`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-fw-cli)
is the program that looks into firmware files and takes them apart.

## Talk to the radio

CAT commands are the text commands that the radio takes from a computer.
[`kenwood-tmd750`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750)
documents them. Without commands after `radio`, each line of the standard input
is one, and the end of the input switches the radio off.

A radio is factory-new and forgets everything, unless a file keeps what it
stores:

```sh
tmd750-emu-cli radio --firmware release.bin --storage radio.bin
```

The file has the settings, memory channels, lists and start-up pictures of the
radio. It can hold callsigns and passwords; on Unix only you can read it.

The main unit runs its own program. The other parts of the radio are stand-ins,
and there is no signal and no sound. The README of `tmd750-emu` lists the parts.

## The firmware file

`--firmware` takes a release of firmware 1.02, an update archive of firmware
1.03, or a deck image, which is the firmware of the main unit alone. The content
tells what a file is.

Without `--firmware`, the variable `TMD750_V102_RELEASE` names the file, or
`TMD750_V103_ZIP` with `--version v103`. The mask and the key of an update
archive always come from variables. `tmd750-emu-cli --help` lists them. They
stand in the environment or in the file `.env` of the working directory, and
[`.env.example`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750-fw-cli/.env.example)
is a file to start with. This shows which ones are set:

```sh
tmd750-emu-cli variables
```

```text
TMD750_V102_RELEASE: release.bin [file], present
TMD750_V103_ZIP: not set
TMD750_V103_KEY: not set
TMD750_V103_PREFIX_MASK: not set
```

No command prints a key or the mask. Keep them out of command lines, logs and
version control.

## Run a program of the operation panel

`head-plan` is for `ex5240-Head_main`, the main program of the operation panel.
It takes the files of the root filesystem from `work/rootfs`, where
`tmd750-fw-cli` writes them:

```sh
tmd750-fw-cli files release.bin --output work/rootfs
# Print the command, and create nothing:
tmd750-emu-cli head-plan --workdir work
# Run it on Linux, in the sandbox bwrap:
tmd750-emu-cli head-plan --workdir work --runner bwrap \
  --qemu /usr/bin/qemu-arm-static --run
```

The program gets empty files in place of the devices, and scripts in place of
the commands that it calls. They are in `work/root`, which is made for the run
and must not exist. The scripts write each call to
`work/root/var/log/tmd750-emu/commands.log`.

`head-plan --prepare` creates the files for inspection. On Windows, the
names under `work/root/sys` use `%3A` for a colon and `%25` for a percent
sign. The radio uses the original Linux names.

To boot a Linux kernel with this root filesystem, take a kernel that was built
for the machine `virt` of QEMU, which has no board like that of the radio:

```sh
tmd750-fw-cli extract release.bin rootfs --output rootfs.img
tmd750-emu-cli full-system-plan --kernel virt-kernel --rootfs rootfs.img
```

## Run a piece of the main unit's program

`mcu-run` starts at the reset, or at the address of `--entry`, and prints why it
stopped, the registers, and the addresses without memory that were used:

```sh
tmd750-emu-cli mcu-run --firmware release.bin --instructions 1000
tmd750-emu-cli mcu-run --firmware release.bin --entry 0xc0010000 \
  --policy exploratory
```

The processor has memory and nothing else: no timers, no interrupts and no
ports. With `--policy exploratory` the run goes on where there is no memory, and
finds zeros there.

## Compare two recordings of a serial line

A recording is a text file with one exchange in a line, its bytes as hexadecimal
digits:

```text
{"request_hex": "49440d", "response_hex": "494420544d2d443735300d"}
```

Both recordings have the same requests. The first reply that differs is printed,
and the exit code is 3:

```sh
tmd750-emu-cli compare before.jsonl --candidate after.jsonl
```

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | An error, such as a file that is not valid, or output that cannot be written |
| 2 | A wrong command line |
| 3 | `compare` found another reply |

## Limits

- The CLI tests use a small test program. The `tmd750-emu` integration tests
  accept deck firmware 1.02 and 1.03.
- The program is tested on Linux, macOS and Windows. `head-plan --run` needs
  Linux.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
