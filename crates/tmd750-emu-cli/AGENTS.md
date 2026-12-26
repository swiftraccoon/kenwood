# tmd750-emu-cli

- This program runs firmware. A command that looks into a firmware file or takes
  it apart belongs to `tmd750-fw-cli`.
- Keep options, variables and exit codes here. `tmd750-emu` simulates, stores
  and runs, and `tmd750-fw` reads firmware files.
- Explain a command and its options in their doc comments, which are the help of
  the program. The README shows the common tasks.
- Print through `cli-console` and end with its exit codes. `compare` ends with 3
  when a reply differs.
- The test `readme_commands_parse` in `src/cli.rs` parses the commands of this
  program in its README and in that of `tmd750-fw-cli`. Test messages and exit
  codes in `tests/`, in a process of their own.
- Without the feature `unicorn` no command runs firmware, and there are no
  variables. Run the tests without the feature and with it:

```bash
cargo test -p tmd750-emu-cli
cargo test -p tmd750-emu-cli --features unicorn
```

## Firmware and variables

The rules for variables in the `AGENTS.md` of `cli-console` hold here too.

- `--firmware` names the file in every command that runs firmware, and
  `FirmwareFile` tells what the file is. Add no option for that.
- Without `--firmware`, a command takes firmware 1.02 unless `--version` says
  otherwise. Refuse a file whose version is not that of its variable.
- Read the mask and the key of an update archive from variables only.
- `.env.example` is in `tmd750-fw-cli` and has the variables of both programs.

## Programs and radios

- Keep preview, preparation and execution apart.
- `head-plan --run` needs `bwrap` on Linux and a static QEMU that the user
  trusts.
- Give a guest neither a serial port nor a storage device of the computer.
- `radio` talks to an emulated radio only, so it sends any command. Its tests
  run the made-up program of `tmd750-emu`, never a firmware image.
