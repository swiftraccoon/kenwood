# tmd750-fw

- Keep the crate offline. The caller supplies paths and streams; environment
  variables, configuration and exit codes belong to `tmd750-fw-cli`.
- Take every input as a path from the caller. Never name a directory or a file
  of one person's setup, in code, tests or documentation.
- Tell a raw from a gzip-compressed file by its content, never by its name.
- Use `PartitionId` for the number of a partition in the firmware, which starts
  at zero, and `PartitionNumber` for the one in Linux, which starts at one.
- Keep byte counts separate from sectors.
- Hash the stored bytes of every file in a manifest, gzip framing included.
- Reject an empty manifest, and a symbolic link below the trusted directory of a
  manifest.
- A read of a part of a gzip file can stop before the trailer. Test joined
  members, truncation and overflow separately from reads of the whole file.
- Run `debugfs` on a private copy of the image. Never mount an image and never
  replay its journal.
- Report superblock flags separately from the differences of two inventories.
- Keep firmware keys, prefix masks, IVs, signatures and release bytes, encoded
  or decrypted, out of messages, test data and version control. An encoded
  prefix reveals its mask, because the decoded magic is public.
- Build test data from made-up masks and published AES vectors.

## Tests with real files

The tests that `cargo test -p tmd750-fw -- --ignored` runs need files that are
not part of this repository. Each variable names one file, which can have any
name, and an image can be raw or gzip-compressed:

- `TMD750_V102_RELEASE`: a 1.02 release. It is enough for most of these tests.
- `TMD750_ROOTFS_IMAGE`: a root filesystem partition that the radio has not
  changed since it was updated to that release.
- `TMD750_METADATA_IMAGE` and `TMD750_BOOT_INFO_IMAGE`: the partitions
  `metadata1` and `data1` of any radio.
- `TMD750_V103_ZIP`: a 1.03 update archive. `TMD750_V103_PREFIX_MASK` and
  `TMD750_V103_KEY` hold its mask and its key as hexadecimal digits.
- `TMD750_DEBUGFS`: the `debugfs` program, if it is not in `PATH`.
