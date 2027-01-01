# pulsar

Records DMR calls from `BrandMeister` master servers over the Internet. Pulsar
logs in with your DMR ID, needs no radio and no hotspot, and saves each call of
the talkgroups that you choose: the received AMBE+2 audio and a description in
JSON. It never transmits, and it does not decode the audio.

## Start

You need a seven-digit DMR ID, an [account] at `BrandMeister` and the
[Hotspot Security] password of this ID, which is not the password of the
website.

[account]: https://help.brandmeister.network/dashboard/register-for-an-account/
[Hotspot Security]: https://help.brandmeister.network/dashboard/hotspot-security/

In the directory of the workspace, copy the sample configuration:

```sh
cp crates/pulsar/pulsar.example.toml pulsar.toml
```

Set `dmr_id`, `host` and `talkgroups` in the copy. Choose talkgroups that the
law and their community allow you to record. Then enter the password, which is
not shown, check the configuration and record:

```sh
read -rs PULSAR_BM_PASSWORD
export PULSAR_BM_PASSWORD
cargo run -p pulsar -- check
cargo run -p pulsar
```

`check` opens no connection. It prints the first error, or what Pulsar will
record:

```text
valid: 1 master connection(s), 2 subscription(s), output dmr-recordings, max 20000 capture records/call
```

Pulsar records until Ctrl-C or SIGTERM. Both save the calls that are still open.
An event on stderr names the JSON file of each saved call. After a lost
connection Pulsar logs in again. `cargo run -p pulsar -- --help` has the options
and the exit codes, and says what else ends the program.

## Settings

`pulsar.toml` begins with the settings that all servers share. A name that is
not in these tables is an error.

| Setting | Value |
| --- | --- |
| `recordings_dir` | directory of the recordings; `dmr-recordings` if not set |
| `max_capture_records_per_call` | how many packets a call may have; must be set |
| `call_hang_secs` | a call ends after this many seconds without a packet; at least 1, 3 if not set |
| `server_timeout_secs` | a connection is lost after this many seconds without a packet from the server; at least 6, 15 if not set |

Then comes a `[[master]]` table for each server:

| Setting | Value |
| --- | --- |
| `name` | your name for the server, a part of the paths; two servers cannot have the same one |
| `host` | host name or IP address, without a scheme or a port |
| `port` | UDP port; 54006 if not set |
| `dmr_id` | your DMR ID, seven digits |
| `password_env` | name of the environment variable that has the password: letters, digits and `_`, no digit first |
| `talkgroups` | the talkgroups to record, 1 to 16777215; at least one, none twice |
| `private_ids` | DMR IDs, none twice; private calls to them are recorded, too; none if not set |
| `bind` | local address and port; any address and a free port if not set. Set `[::]:0` to reach a host name over IPv6 |

Pulsar keeps the packets of a call in memory until it ends. A call with more
than `max_capture_records_per_call` packets is not saved, and Pulsar ends with
an error. 20000 packets are 20 minutes of voice, or less if the server also
sends packets without voice.

Never write the password into `pulsar.toml`.

## Recordings

Each call has two files with the same name:

```text
dmr-recordings/BM-US-CHICAGO/GROUP-91/2026-01-02/
    20260102T030405678Z_W1AW-3101234_TG91_0000002A.ambe
    20260102T030405678Z_W1AW-3101234_TG91_0000002A.json
```

- The directories are the server, the destination and the date. The name has the
  start of the call, the station, the destination and the sequence number of the
  first voice packet. Dates and times are UTC.
- The `.ambe` file has the voice packets as they arrived.
- The `.json` file has both sides of the call, the times, the reason why it
  ended and the packets without voice. It is saved last: a recording is complete
  when it exists. An `.ambe` file alone is left over from a failure.
- No file is replaced. Several recorders can share a directory.

The module [`pulsar::writer`] has the layout of both files and all forms of the
names.

[`pulsar::writer`]: https://swiftraccoon.github.io/kenwood/pulsar/writer/

## Record from your own program

```toml
[dependencies]
tokio = { version = "1", features = ["macros", "rt-multi-thread", "time"] }

[dependencies.pulsar]
git = "https://github.com/swiftraccoon/kenwood"
```

This program records for an hour, or until something fails:

```rust,no_run
use std::{path::Path, time::Duration};

use pulsar::{config::Config, session::Recorder};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load(Path::new("pulsar.toml"))?;
    let mut recorder = Recorder::start(config)?;
    tokio::select! {
        failed = recorder.wait() => failed?,
        () = tokio::time::sleep(Duration::from_secs(3600)) => {
            recorder.shutdown().await?;
        }
    }
    Ok(())
}
```

If your packets come from another source, `pulsar::capture` joins them to calls
and `pulsar::writer` saves these.

## Limits

- A server sends one call at a time on a connection. A call hides another one
  that overlaps it, whichever of your talkgroups the two are on.
- No crate of the workspace decodes AMBE+2, so there is no WAV file. `mbelib-rs`
  decodes the AMBE of D-STAR, which is another format.
- 32 finished calls can wait for the disk. A connection that has another one
  receives nothing until there is room, and packets can get lost.
- The traffic with the server is not encrypted; see the limits of
  [`dmr-rewind`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dmr-rewind).
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
