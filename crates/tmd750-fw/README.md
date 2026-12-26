# tmd750-fw

Takes firmware files of the Kenwood TM-D750 apart, shows what is in them,
verifies them and compares their root filesystems. It also reads images of the
radio's flash memory.

You bring the files: the crate contains no firmware and no key, and it does not
talk to a radio. The program
[`tmd750-fw-cli`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-fw-cli)
does the same without programming, and
[`tmd750-emu-cli`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu-cli)
runs the firmware on a computer.

## Start

```toml
[dependencies]
tmd750-fw = { git = "https://github.com/swiftraccoon/kenwood" }
```

A release holds the software of the operation panel, which is a Linux system,
and the firmware of the main unit, which is called the deck. This writes one
part of each to a new file:

```rust,no_run
use std::fs::File;
use tmd750_fw::mcu::DeckFirmware;
use tmd750_fw::release::{FirmwareFile, Part};

let release = FirmwareFile::open("release.bin")?;
// The firmware of the main unit, with the versions of its three sections.
let deck = release.read_part(Part::Deck)?;
for section in DeckFirmware::parse(&deck)?.sections() {
    println!("{} {} bytes", section.version(), section.length());
}
std::fs::write("deck.bin", &deck)?;
// The root filesystem of the operation panel, an ext4 image of 265 MiB.
let mut rootfs = File::create_new("rootfs.img")?;
release.write_part(Part::Rootfs, &mut rootfs)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`FirmwareFile::open` finds out from the content what a file is: a release of
firmware 1.02, an update archive of firmware 1.03, or one part of them, such as
the deck image. Every file except the archive can be raw or gzip-compressed, and
each can have any name. Offsets count bytes of the raw file.

## What is in which file

| File | Read it with | What you get |
| --- | --- | --- |
| Release 1.02, update archive 1.03 | `release::FirmwareFile` | versions, and each part as bytes or as a file |
| Deck image | `mcu::DeckFirmware` | versions and places of the sections, reset address |
| Boot image, partition 3 or 4 | `release::FirmwareFile`, `dtb::parse_dtb_info` | the device tree: model, memory, kernel arguments |
| Root filesystem, partition 6 or 7 | `rootfs::Inventory` | each file with mode, owner and SHA-256 |
| `metadata1`, `metadata2`, partition 1 or 2 | `firmware::BootMetadata` | the active boot bank |
| `data1`, partition 10 | `firmware::BootInfo` | the boot side, and the versions on both sides |
| The whole flash memory | `gpt::parse_disk` | the partition table |

## Firmware 1.03

The update archive of firmware 1.03 is a ZIP file behind an encoded prefix, and
the release in it is encrypted. Reading it takes a mask of 8 bytes and a key of
32 bytes, which you must have:

```rust,no_run
use tmd750_fw::firmware::PrefixMask;
use tmd750_fw::release::{FirmwareFile, FirmwareKey, Part};

// Hexadecimal digits, 16 for the mask and 64 for the key.
let mask: PrefixMask = std::env::var("TMD750_V103_PREFIX_MASK")?.parse()?;
let key: FirmwareKey = std::env::var("TMD750_V103_KEY")?.parse()?;

let mut archive = FirmwareFile::open("update.zip")?;
archive.unlock(mask, key)?;
std::fs::write("deck.bin", archive.read_part(Part::Deck)?)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The release of 487 MB is held in memory. No error and no `Debug` text shows the
mask or the key.

## Images of the flash memory

`firmware::PARTITIONS` lists the 20 partitions of the operation panel with their
names, places and lengths. Linux counts them from one, as in `/dev/mmcblk1p6`:
that is a `PartitionNumber`. The firmware counts them from zero: a
`PartitionId`. `image::read_range` reads a part of an image, for the types of
the table above that take bytes.

## Verify files

An `artifact::FirmwareSet` lists the files below a directory with their lengths
and SHA-256 digests. It is saved as JSON, and `verify` compares the files with
it later:

```rust,no_run
use std::path::Path;
use tmd750_fw::artifact::{Artifact, ArtifactKind, ArtifactOrigin, FirmwareSet};
use tmd750_fw::release::FirmwareVersion;

let images = Path::new("images");
let deck = Artifact::from_file(images, ArtifactKind::Deck, "deck.bin", ArtifactOrigin::Factory)?;
let mut set = FirmwareSet::new(FirmwareVersion::V102);
set.insert(deck)?;
set.store(Path::new("files.json"))?;
// Later:
let files = FirmwareSet::load(Path::new("files.json"))?.verify(images)?;
println!("{} files are unchanged", files.count());
# Ok::<(), Box<dyn std::error::Error>>(())
```

The digests are those of the files as they are stored, so a compressed image has
another one than the raw image.

## Compare root filesystems

This lists what a radio has changed in its root filesystem. It needs the program
`debugfs` of e2fsprogs:

```rust,no_run
use std::path::Path;
use tmd750_fw::release::FirmwareFile;
use tmd750_fw::rootfs::Inventory;

let debugfs = Path::new("debugfs");
let release = Inventory::read(&FirmwareFile::open("release.bin")?, debugfs)?;
let radio = Inventory::read(&FirmwareFile::open("p6.img")?, debugfs)?;
let changes = release.compare(&radio);
println!("missing {:?}, added {:?}", changes.missing, changes.added);
println!("other content {:?}, other owner or mode {:?}", changes.content, changes.metadata);
# Ok::<(), tmd750_fw::Error>(())
```

## Test your own program

With the feature `testing`, the module `testing` makes small releases and update
archives that hold no firmware.

## Limits

- Only releases of firmware 1.02 and 1.03 are read. Others are refused.
- `rootfs::Inventory::extract` writes the files of an image to a directory. It
  exists on Unix only, and firmware 1.02 has names that differ only in upper and
  lower case, so the file system must keep them apart.
- The API is experimental.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
