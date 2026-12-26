# durable-file

Leaf crate on the standard library alone: both radio libraries depend on it, so
a dependency here is one of every program. It blocks and knows no runtime.

## Rules

- Every crate of the workspace writes a file that has to appear whole or not at
  all with this crate, and has no temporary name, hard link or rename of its own
  for that.
- A file that grows in place, such as a journal, starts with `create_empty`; its
  owner appends and syncs.
- A file that one program at a time uses is locked with `LockedFile`, never with
  `File::try_lock` alone: a program that is being started has a copy of every
  open file, which keeps such a lock after the file is closed.
- Diagnostic logs, scratch copies and extracted directory trees do not need this
  crate.
- Each step that can fail asks the `Hook` first. The tests in `src/tests.rs`
  make every step fail through it; a program tests how it reacts to an error,
  not these steps again.
- A new step needs a `Step` variant, its words in `Step::failure`, and a test
  that says what is on the disk after it fails.
- `took_effect` and `left_behind` are promises to callers that report whether a
  recording or a journal is there. Set them where the step fails.

## Gotchas

- Systems report a missing hard link differently: macOS with code 45 on FAT and
  exFAT, Linux with `EPERM`. Take every failure but `AlreadyExists` for it.
- `File::sync_all` is `F_FULLFSYNC` on macOS and takes milliseconds.
- The temporary name does not contain the final one, which may have the full
  length that the file system allows.
- Code under `cfg(unix)` leaves unused names behind on Windows. Lint for it:
  `cargo clippy -p durable-file --all-targets --target x86_64-pc-windows-gnu`.
