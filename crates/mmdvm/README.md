# mmdvm

Runs a modem that speaks the MMDVM protocol, over a stream that your program has
opened. A tokio task asks the modem for its status, sends voice when the modem
has space for it, and returns what arrives as events. On top of that, the module
`dstar` receives and transmits D-STAR calls.

[`mmdvm-core`] has the frames of the protocol. Two crates make a radio a modem:
[`kenwood-thd75`] a TH-D75, and [`kenwood-tmd750`] a TM-D750.

[`mmdvm-core`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/mmdvm-core
[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750

## Start

```toml
[dependencies]
mmdvm = { git = "https://github.com/swiftraccoon/kenwood", features = ["dstar"] }
tokio = { version = "1", features = ["io-util", "macros", "rt-multi-thread"] }
```

This program needs no modem, because the other end of its stream plays one:

```rust
# #[cfg(feature = "runtime")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use mmdvm::{AsyncModem, Event};
    use tokio::io::AsyncWriteExt;

    let (stream, mut other_end) = tokio::io::duplex(1024);
    let mut modem = AsyncModem::spawn(stream);

    other_end.write_all(b"\xE0\x09\x00\x01MMDVM").await?; // a version reply
    let Some(Event::Version(version)) = modem.next_event().await else {
        return Err("no version".into());
    };
    assert_eq!(version.description(), "MMDVM");

    let _stream = modem.shutdown().await?.into_transport();
    Ok(())
}
# #[cfg(not(feature = "runtime"))]
# fn main() {}
```

For a real modem, pass a serial port of `tokio-serial`, a TCP connection, a
`StreamAdapter` of `kenwood-transport`, or any other stream that is `AsyncRead`,
`AsyncWrite`, `Send` and `Unpin`.

## Receive and transmit D-STAR

```rust,no_run
# #[cfg(feature = "dstar")]
/// Prints for a minute who calls whom. `stream` leads to a TH-D75 in Reflector
/// Terminal mode.
async fn listen<S: mmdvm::Transport + 'static>(
    stream: S,
) -> Result<S, Box<dyn std::error::Error>> {
    use mmdvm::dstar::{DstarEvent, DstarModem, DstarModemConfig};
    use mmdvm::{AsyncModem, DstarConfiguration};
    use std::time::{Duration, Instant};

    let modem = AsyncModem::spawn(stream);
    let station = DstarModemConfig::new("N0CALL")?;
    let setup = DstarConfiguration::th_d75_terminal();
    let mut modem = DstarModem::initialize(modem, station, setup)
        .await
        .map_err(|(_modem, error)| error)?;

    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        match modem.next_event().await? {
            Some(DstarEvent::StationHeard(station)) => {
                println!("{} calls {}", station.callsign, station.destination);
            }
            Some(DstarEvent::TextMessage(text)) => println!("{text}"),
            _ => {} // `None` when nothing arrived for 500 ms
        }
    }
    Ok(modem.into_modem().shutdown().await?.into_transport())
}
```

A TM-D750 takes `DstarConfiguration::tm_d750_terminal`, and a modem that is no
radio `mmdvm_v1` or `mmdvm_v2`. The module `dstar` lists the events of a call in
their order.

To transmit, call `send_header`, then `send_voice` every 20 ms and `send_eot` at
the end. They return as soon as the frame waits in a queue.

Nothing else is transmitted, unless you switch the echo on:
`DstarModemConfig::with_echo` sends the voice of a station back that calls `E`.

## When something is full or late

| What | Limit | What happens then |
| --- | --- | --- |
| events that your program has not read | 256 | The oldest are lost. `Event::EventsDropped` says how many, and the next event is the oldest of those that are left. |
| frames that wait to be sent | 64 | `ShellError::BufferFull`: the new frame is not queued. |
| voice of a call to the echo | 60 s | `DstarEvent::EchoRecordingAborted`: nothing is sent back. |
| answer to a new mode or configuration | 2 s | `ShellError::ResponseTimeout`. If the command was written, the next one is refused until the modem has answered. |
| one write | 5 s | `Event::Fatal`: the task has ended, and the stream is lost. |
| frames that wait at `shutdown` | 2 s | They are not sent. `ShutdownSummary::dropped_frames` counts them. |

## Features

| Feature | Adds |
| --- | --- |
| `runtime`, on by default | `AsyncModem` with its events, and `DstarConfiguration` |
| `dstar` | the module `dstar`; includes `runtime` |
| `probe` | the module `probe`, which asks a modem once which one it is, without a task; works without `runtime` |

## Limits

- Tried with a radio: the configuration of a TH-D75, without a call, and that of
  a TM-D750 with firmware 1.02, with calls to the radio. A call from a radio was
  tried only with the firmware of the TM-D750, 1.02 and 1.03, in an emulator.
- Not tried with a modem: `mmdvm_v1` and `mmdvm_v2`, which follow [`MMDVMHost`].
- D-STAR is the only mode that it configures. `AsyncModem::send_raw` sends any
  other command, and frames of other modes arrive as `Event::UnhandledResponse`.
- The API is experimental and changes without notice.

Portions of the crate are derived from `MMDVMHost` by Jonathan Naylor G4KLX,
2015-2026, under GPL-2.0-or-later.

[`MMDVMHost`]: https://github.com/g4klx/MMDVM-Host/blob/be804801ac33f5b5d93278a2ad1507db0c269023/Modem.cpp

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
