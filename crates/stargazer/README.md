# stargazer

Records D-STAR reflectors over the Internet. Stargazer links to the modules that
you choose, only listens, and saves each transmission as audio, as the received
frames and as a description in JSON. It needs no radio. It can also show which
reflectors are busy, and download the recordings that REF reflectors publish.

## Start

Recording works on macOS and Linux. In the directory of the workspace, copy the
sample settings:

```sh
cp crates/stargazer/stargazer.example.toml stargazer.toml
```

Set `callsign` in the copy, and the reflector with its modules. The comments in
the file explain each setting. Then record:

```sh
cargo run -p stargazer
```

Stargazer records until Ctrl-C, which saves the transmissions that are still
open. An event on stderr says when a target, which is a module of a reflector,
is linked, and names the JSON file of each recording:

```text
2026-01-02T03:04:01.211795Z  INFO stargazer::session: linked target=REF030-C peer=192.0.2.30:20001
2026-01-02T03:04:44.577432Z  INFO stargazer::session: recorded path=recordings/REF030-C/2026-01-02/20260102T030405Z_W1AW_1A2B.json
```

After a lost link Stargazer links again. `cargo run -p stargazer -- --help` has
the options, the commands and the exit codes; `--help` after a command explains
it.

## Try it without the Internet

The workspace has a reflector for tests. This table in `stargazer.toml`, in
place of the other one, records its module A:

```toml
[[record]]
reflector = "XRF000"
protocol = "dextra"
host = "127.0.0.1"
modules = ["A"]
```

Start the reflector and the recorder, each in its own terminal, then send 1.2
seconds of silence from a third one:

```sh
cargo run -p dstar-gateway-server --bin polaris
cargo run -p stargazer
cargo run -p dstar-gateway --example send_voice -- N0CALL XRF000 127.0.0.1:30001 A --transmit
```

## Recordings

Each transmission has three files with the same name:

```text
recordings/REF030-C/2026-01-02/
    20260102T030405Z_W1AW_1A2B.ambe
    20260102T030405Z_W1AW_1A2B.wav
    20260102T030405Z_W1AW_1A2B.json
```

- The directories are the target and the date. The name has the start of the
  transmission, the station and the stream ID. Dates and times are UTC. A
  station is `UNKNOWN` if its header did not arrive. If there is a recording
  with the name, a number follows: `-1` to `-999`.
- The `.ambe` file has the frames as they arrived. The type
  `stargazer::features::FrameArchive` describes its layout and reads it.
- The `.wav` file has the audio: one channel, 8000 samples per second, 16 bits.
  Lost frames are filled in, so it is as long as the transmission. The setting
  `write_wav` switches it off.
- The `.json` file is the description. It is saved last: a recording is complete
  when it exists. Files without it are left over from a failure.
- No file is replaced.

The description has these fields. A dot leads into an object, and `[]` into each
element of a list. Unless the table says otherwise, a field without a value is
`null`.

| Field | Meaning | Unit or values |
| --- | --- | --- |
| `schema` | layout of this file | `stargazer-recording/1` |
| `writer` | program that wrote it | such as `stargazer/0.2.0` |
| `reflector`, `module` | the target | such as `REF030` and `C` |
| `protocol` | protocol of the link; none after an import | `dplus`, `dextra`, `dcs` |
| `host` | the reflector in the settings; none after an import | host and port |
| `peer` | where the frames came from; none after an import | IP address and port |
| `stream_id` | number that the frames of the transmission share | 4 hexadecimal digits |
| `started_at` | when its first packet came | UTC |
| `ended_at` | when the recording ended | UTC |
| `duration_s` | length of the audio | seconds |
| `end_reason` | why the recording ended | `eot`: the station ended it; `inactivity`: no packet came any more; `disconnect`: the link ended; `shutdown`: the recorder or the target was stopped; `capture_limit`: it reached `max_capture_seconds` |
| `header` | the header; none if it did not arrive | object |
| `header.my_callsign` | the station | text |
| `header.my_suffix` | the note behind its callsign | text |
| `header.ur_callsign` | the destination | text; `CQCQCQ` is everybody |
| `header.rpt1`, `header.rpt2` | the repeater or module that received it, and the one to which it was sent | text |
| `header.flags` | flags of the header | 3 bytes as numbers |
| `header.raw_hex` | the header with its checksum | 41 bytes in hexadecimal |
| `header.diagnostics` | notes: what is unusual about the header, or that it comes from a packet log | list of texts |
| `frames.received` | frames that arrived | frames of 20 ms |
| `frames.expected` | frames that were sent: received and lost | frames |
| `frames.gaps` | frames that got lost, by the sequence numbers | frames |
| `fec.corrected_bits` | bits of the speech that the error correction changed | bits |
| `fec.frames_with_errors` | frames with such bits | frames |
| `fec.erasure_frames` | frames that the sender marks as lost | frames |
| `fec.tone_frames` | frames with a tone instead of speech | frames |
| `slow_data.text` | first text of the station | up to 20 characters |
| `slow_data.text_hex` | the text if it is not printable ASCII; else the field is missing | 20 bytes in hexadecimal |
| `slow_data.dprs` | positions that the station sent | list of objects |
| `slow_data.dprs[].callsign` | the station, as the position names it | text |
| `slow_data.dprs[].lat`, `slow_data.dprs[].lon` | the position; north and east are positive | degrees |
| `slow_data.dprs[].symbol` | code of the APRS symbol, without its table | 1 character |
| `slow_data.dprs[].comment` | text after the position | text |
| `slow_data.dprs[].at_frame` | received frame that completed the position | index from 0 |
| `audio.wav` | whether there is a `.wav` file | `true`, `false` |
| `audio.concealed_frames` | lost frames that the audio fills in | frames |
| `audio.error` | why the audio was not saved; else the field is missing | text |

## Control the recorder

These commands go to the running recorder that uses the same settings file:

```sh
cargo run -p stargazer -- ctl status
cargo run -p stargazer -- ctl disable REF030-C
cargo run -p stargazer -- ctl enable REF030-C
cargo run -p stargazer -- ctl reload
```

A disabled target stays disabled, also after a restart, until you enable it.
`reload` reads the settings file again and starts and stops targets as it says.
The other settings need a restart of the recorder.

## Find busy reflectors

The website DPLUSMON of NJ6N shows the latest transmissions on many gateways.
`survey` collects them until Ctrl-C, and `report` ranks the modules by what is
collected:

```sh
cargo run -p stargazer -- survey --operator N0CALL
cargo run -p stargazer -- report --window-hours 24
```

```text
DPLUS voice activity: last 24h (1204 events archived)
REFLECTOR  MODULE TRANSMISSIONS  STATIONS  LAST HEARD (UTC)
REF030     C                311        42  2026-01-02 03:04:05
REF001     A                 87        19  2026-01-02 02:58:11
```

The website learns the callsign. If you leave `--operator` out, it is the one in
the settings file.

## Get the recordings of a reflector

A REF reflector can publish the transmissions of each day on its dashboard.
`harvest` downloads what your recordings lack, here for one day and one target.
With `--dry-run` it only says how much that is:

```sh
cargo run -p stargazer -- harvest --date 2026-01-02 --target REF030-C --dry-run
cargo run -p stargazer -- harvest --date 2026-01-02 --target REF030-C
cargo run -p stargazer -- import-dvrec
```

The files go to the directory `published` beside the recordings of the day.
`import-dvrec` makes recordings from the packet logs among them, for the
transmissions that the recorder missed.

## In your own program

```toml
[dependencies.stargazer]
git = "https://github.com/swiftraccoon/kenwood"
```

This makes a WAV file from the frames of a recording:

```rust,no_run
use stargazer::{audio::DecodedAudio, features::FrameArchive, wav};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("recording.ambe")?;
    let frames: Vec<_> = FrameArchive::from_bytes(&file)?.iter().collect();
    let audio = DecodedAudio::from_frames(&frames)?;
    std::fs::write("recording.wav", wav::encode(audio.pcm())?)?;
    Ok(())
}
```

`stargazer::control` has the whole recorder. If your frames come from another
source, `stargazer::capture` joins them to transmissions and `stargazer::writer`
saves these.

## Limits

- Record and download only what the law and the owner of the reflector allow.
- Recording and `ctl` need Unix sockets, which Windows does not have. The other
  commands work there, too.
- `survey` knows only what gateways report to the website, and misses
  transmissions when more than a page of them come between two polls.
- `harvest` takes a published and a local transmission for the same one if
  station, stream ID and time agree. It does not compare their frames.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
