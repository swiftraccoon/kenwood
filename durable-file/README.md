# durable-file

Files that appear whole or not at all. The content is written under a temporary
name in the same directory and put on the disk; only then the file gets its
name. The crate needs the standard library alone.

## Start

```rust
use std::io::ErrorKind;

use durable_file::Access;

# let directory = tempfile::tempdir()?;
# let path = directory.path().join("settings.json");
// Write a new file. One that exists is never overwritten.
durable_file::create_new(&path, b"{}", Access::Standard)?;
let error = durable_file::create_new(&path, b"[]", Access::Standard);
assert!(error.is_err_and(|error| error.kind() == ErrorKind::AlreadyExists));

// Write a file in place of the old one.
durable_file::replace(&path, b"[]", Access::Standard)?;
assert_eq!(std::fs::read(&path)?, b"[]");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`Access::Private` makes a file that only its user can read.

## What it offers

| Item | Use |
| --- | --- |
| `create_new` | write a new file |
| `replace` | write a file in place of the one with its name |
| `Writer` | the same two for content that comes in parts |
| `create_empty` | create a file that grows in place, such as a journal |
| `create_directory` | create one directory that does not exist yet |
| `create_directories` | create a directory and those above it |
| `remove_file` | remove a file |
| `LockedFile` | keep other programs from using an open file |
| `check_new` | tell early whether `create_new` can take a name |

Every call blocks, and one that changes something waits for the disk.
Asynchronous code calls them on a thread for blocking work.

## After a failure

An `Error` names the path, the step and the cause, and answers two questions:

- `took_effect`: whether the change was made all the same. Until the finished
  file gets its name nothing has changed: a new file is not there, and a file to
  replace is as it was. If only a later step fails, the complete file has its
  name; the text of the error says whether a loss of power can still undo that.
- `left_behind`: which file or directory could not be removed again.

A program that is killed can leave a file `.durable-file-<process>-<number>.tmp`
in the directory. No later call uses it, and it can be deleted.

## Systems

- **Unix**: each call puts the changed directory on the disk as well, so a new
  name survives a loss of power. `Access::Private` stands for the modes 0600 and
  0700.
- **Windows** has neither: the content is put on the disk, the name is left to
  the file system, and a private file is like any other.
- **FAT and exFAT cards** have no hard links, which give a finished file its
  name only if nothing else has it. There an empty file takes the name first,
  and the finished file replaces it. A program that is killed between the two
  steps leaves the empty file.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
