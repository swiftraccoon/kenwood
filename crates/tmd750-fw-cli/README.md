# tmd750-fw-cli

Looks into firmware files of the Kenwood TM-D750, takes them apart, compares and
verifies them. It needs no radio, runs no firmware and changes no file.

## Start

You bring the firmware file; none comes with the program. In a copy of
[this repository](https://github.com/swiftraccoon/kenwood) and with
[Rust](https://www.rust-lang.org/tools/install) installed, name one:

```sh
cargo run --release -p tmd750-fw-cli -- inspect release.bin
```

The output starts like this and goes on with the versions:

```text
release of firmware 1.02
panel offset 0x0, length 0x1b73f5a0
boot-a offset 0x2c4, length 0x76c92
boot-b offset 0x76f56, length 0x76c92
rootfs offset 0xedbe8, length 0x1090d000
```

A release holds the software of the operation panel, which is a Linux system,
and the firmware of the main unit, which is called the deck.

`cargo build --release -p tmd750-fw-cli` makes the program
`target/release/tmd750-fw-cli`, which runs without `cargo`. The rest of this
page writes `tmd750-fw-cli` for it.

## Which files it reads

Where a command takes a release, it also takes an update archive of firmware
1.03, or the image of one part. The content tells what a file is, so it can have
any name, and no option says it. Every file except the archive can be raw or
gzip-compressed. [Firmware 1.03](#firmware-103) says what an archive needs.

## Commands

| Command | What it does |
| --- | --- |
| `inspect` | Prints what a file is, its versions and where its parts are |
| `extract` | Writes one part to a new file |
| `files` | Writes the files of the root filesystem to a new directory |
| `inventory` | Lists the files of the root filesystem |
| `compare-rootfs` | Compares two root filesystems |
| `dtb` | Prints the kernel's device tree |
| `deck` | Prints where the main unit's program starts and where its sections are |
| `manifest` | Saves the lengths and SHA-256 digests of files |
| `verify` | Checks files against a manifest |
| `layout` | Lists the partitions of the flash memory |
| `metadata` | Prints which bank of boot images is active |
| `boot-info` | Prints the active boot side and the versions on both sides |

`tmd750-fw-cli COMMAND --help` explains one command with its files and options.

## Take a file apart

```sh
# The firmware of the main unit:
tmd750-fw-cli extract release.bin deck --output deck.bin
# The root filesystem of the operation panel, a raw ext4 image:
tmd750-fw-cli extract release.bin rootfs --output rootfs.img
```

The other parts are `panel`, `boot-a`, `boot-b` and `dtb`. An existing file is
not replaced.

[`tmd750-emu-cli`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu-cli)
runs the firmware of the main unit. It also runs the main program of the
operation panel, and takes the files of the root filesystem for that from a
directory:

```sh
tmd750-fw-cli files release.bin --output work/rootfs
tmd750-emu-cli head-plan --workdir work
```

`files` needs Unix and a file system that keeps names apart that differ only in
upper and lower case. On macOS, make a case-sensitive volume for the output.

## Compare root filesystems

This prints what a radio has changed in its root filesystem. `p6.img` is an
image of its partition 6:

```sh
tmd750-fw-cli compare-rootfs release.bin p6.img
```

After a line about each of the two, the output is like this:

```text
missing=0
added=1
added "/var/log/example.log"
content=1
content "/var/lib/example/state"
metadata=0
```

`compare-rootfs`, `inventory` and `files` need the program `debugfs` of
e2fsprogs. When it is not in `PATH`, name it with `--debugfs /path/to/debugfs`.

## Verify files

`manifest` saves the digests of files below a directory in a new JSON file, and
`verify` compares the files with it later:

```sh
tmd750-fw-cli manifest release.bin.gz --partition 6=p6.img \
  --root images --output files.json
tmd750-fw-cli verify files.json --root images
```

A file is read as it is stored, so a compressed image has another digest than
the raw one. Without a release, `--version v102` or `--version v103` says to
which firmware the partitions belong.

## Firmware 1.03

The update archive of firmware 1.03 is encrypted. To read it, set two variables
to hexadecimal digits, in the environment or in the file `.env` of the working
directory:

- `TMD750_V103_PREFIX_MASK`: the mask of its prefix, 16 digits
- `TMD750_V103_KEY`: the key of the release in it, 64 digits

[`.env.example`](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750-fw-cli/.env.example)
is a file to start with. The commands are the same as for a release:

```sh
tmd750-fw-cli inspect update.zip
tmd750-fw-cli extract update.zip deck --output deck.bin
```

Without a variable, `inspect` prints what it can see and names the variable; the
other commands end with an error that names it. No command prints the mask or
the key. Keep them out of command lines, logs and version control.

The release in the archive is held in memory: 487 MB.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | An error, such as a file that is not valid, or output that cannot be written |
| 2 | A wrong command line |
| 3 | `compare-rootfs` found differences |

## Limits

- Releases of other versions than 1.02 and 1.03 are refused.
- A 1.02 release has a second copy of both images, which no command reads.
- `dtb` knows the place of the device tree in the boot images of firmware 1.02,
  and looks at the same place in others.
- Signatures are not checked.

The library
[`tmd750-fw`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-fw)
does the work.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
