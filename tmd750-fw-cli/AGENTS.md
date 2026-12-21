# tmd750-fw-cli

- Keep this program a thin interface to `tmd750-fw`. The caller names every
  file. Keep emulator configuration and radio I/O out of these commands.
- Explain a command and its options in their doc comments, which are the help of
  the program. The README shows the common tasks.
- Where a command reads a release, it takes a release, an update archive or an
  image, and `FirmwareFile` tells which it is. Add no option for that.
- Read the mask and the key of a 1.03 archive from `TMD750_V103_PREFIX_MASK` and
  `TMD750_V103_KEY` only, and only when the file is an archive. Keep them out of
  options, messages and test data. A test makes up its own.
- `.env.example` is for `tmd750-emu-cli` too, whose tests read it.
- Resolve the inputs of `manifest` under `--root`, and its output against the
  working directory. Require a new output file.
- The number in `--partition 6=rootfs.img` is the one that Linux uses, which
  starts at one.
- Print through `cli-console` and end with its exit codes: success 0, an error
  1, a wrong command line 2 and differences 3.
- Keep the codes and the output of `compare-rootfs` covered by process tests.
- The test `readme_commands_parse` in `src/main.rs` parses the commands of this
  program in its README and in that of `tmd750-emu-cli`, which needs files that
  this program writes. Test behavior in `tests/`, in a process of its own.
- On Linux with e2fsprogs, compare real ext4 images with
  `cargo test -p tmd750-fw-cli --test commands -- --ignored --exact compare_disposable_ext4_images`.
