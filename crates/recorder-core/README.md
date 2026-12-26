# recorder-core

What the recorders [`pulsar`] for DMR and [`stargazer`] for D-STAR have in
common: the files of a recording, the header of its archive, and the waits
between two attempts to connect. What a frame, a station or the end of a
recording is differs between the two and stays with them.

[`pulsar`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/pulsar
[`stargazer`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/stargazer

## Start

```rust
use recorder_core::{ArchiveHeader, RecordingFiles, file_name_part};

const HEADER: ArchiveHeader = ArchiveHeader {
    magic: *b"EXAMPLE1",
    version: 1,
    record_len: 9,
};

# let directory = tempfile::tempdir()?;
# let directory = directory.path().join("2026-01-02");
let frames = [[0_u8; 9], [1; 9]];
let mut archive = HEADER.begin(frames.len())?;
archive.extend(frames.iter().flatten());

// The archive takes the stem, the metadata completes the recording.
let stem = format!("20260102T030405Z_{}", file_name_part("w1aw/p"));
let files = RecordingFiles::create(&directory, &stem, &archive)?;
let metadata = files.finish(&serde_json::json!({ "frames": frames.len() }))?;
assert_eq!(metadata, directory.join("20260102T030405Z_W1AW-P.json"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What it offers

| Item | Use |
| --- | --- |
| `RecordingFiles` | save archive, audio and metadata under one stem |
| `ArchiveHeader` | write and read the first 16 bytes of an archive |
| `Backoff` | how long to wait before the next attempt to connect |
| `file_name_part` | turn a call sign or a label into part of a file name |
| `numbered_names` | the names to try when the first one is taken |
| `hex_lower`, `utc_millis` | bytes and times as the metadata has them |

The calls that save a file block until it is on the disk. Asynchronous code
makes them on a thread for blocking work.

## The files of a recording

A recording is complete when its `<stem>.json` exists. `<stem>.ambe` or
`<stem>.wav` without it are left over from a failure; readers skip them, and no
later recording gets their stem.

[`durable-file`] writes each file, and says what a loss of power can do on which
system and which file a killed program can leave behind.

[`durable-file`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/durable-file

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
