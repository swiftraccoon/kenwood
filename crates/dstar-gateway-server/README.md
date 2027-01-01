# dstar-gateway-server

A D-STAR reflector for a program on tokio: stations link to one of its modules
and hear each other. It takes links by `DExtra`, `DPlus` and `DCS`.

To start a reflector without writing a program, take
[`polaris`](https://github.com/swiftraccoon/kenwood/tree/main/crates/polaris),
which is one for tests.

## Quick start

```toml
[dependencies]
dstar-gateway-core = { git = "https://github.com/swiftraccoon/kenwood" }
dstar-gateway-server = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "signal"] }
```

This reflector speaks all three protocols and stops at Ctrl-C:

```rust,no_run
use dstar_gateway_core::Module;
use dstar_gateway_server::{AllowAllAuthorizer, Reflector, ReflectorConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ReflectorConfig::builder()
        .callsign("XRF000".parse()?)
        .modules([Module::A, Module::B])
        .bind("0.0.0.0:30001".parse()?)
        .cross_protocol_forwarding(true)
        .build()?;
    let reflector = Reflector::new(config, AllowAllAuthorizer);
    let shutdown = reflector.shutdown_handle();
    let mut running = tokio::spawn(reflector.run());
    tokio::select! {
        ended = &mut running => return Ok(ended??), // it has failed
        signal = tokio::signal::ctrl_c() => signal?,
    }
    shutdown.shutdown();
    Ok(running.await??)
}
```

While it runs, link to its module A with an example of this workspace:

```bash
cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
```

This prints `linked to XRF000 A at 127.0.0.1:30001`, and then for one minute
what happens there.

- With several protocols, each takes its standard port at the address:
  `DExtra` 30001, `DPlus` 20001, `DCS` 30051. `ReflectorConfig::bind_addr_for`
  has the rules.
- `disable` turns a protocol off.
- Without `cross_protocol_forwarding`, a station hears only those that speak its
  own protocol.

## Who may link, and who may talk

A `ClientAuthorizer` decides about every request for a link: the station may
talk, may only listen, or is refused. Nothing proves that the callsign in a
request is the station's own. The example `access_list` reads the stations from
a file:

```bash
printf 'ban W1AW\nlisten N0CALL\n' > access.txt
cargo run -p dstar-gateway-server --example access_list -- 127.0.0.1:30001 access.txt
```

## What the stations hear

- A module carries one transmission at a time. The station that starts first has
  the module until it ends, or until it has been silent for two seconds.
- A station that has begun in the meantime is heard from then on, if its header
  comes again. `DCS` has it in every packet. With `DExtra` and `DPlus`,
  `ircDDBGateway` sends it at the start only; such a station is heard with its
  next transmission.
- If a station falls silent, unlinks or is removed while it talks, the others
  get the end of its transmission from the reflector.
- `DExtra` and `DCS` stations choose the module. `DPlus` stations cannot; they
  get the first one.
- A station has one link. If it asks for another module, or with another
  callsign, the first link ends.

## Who links, and who talks

A `Reflector` logs with `tracing`. The level `info` has:

- the address at which it takes links, for each protocol;
- who links, and who unlinks or is refused, with the reason;
- each transmission when it begins and when it ends, with the reason for the
  end;
- stations that nobody hears, because another one has the module.

`Reflector::events` tells a program who links and who talks, and gives it every
frame. The example `json_log` writes the log as JSON.

A program that has its packets from elsewhere uses a `ProtocolEndpoint` for each
protocol: it takes a datagram and returns the answers, the events and who gets
the voice.

## Limits

Each of these is a setting of `ReflectorConfig`:

| Limit | Default |
|---|---|
| stations for each protocol | 250 |
| stations on a module, for each protocol | 50 |
| voice packets per second to a station | 60; a transmission has up to 57 |
| silence after which a station is removed | 30 s |
| silence after which a transmission is over | 2 s |

- A station to which five packets in a row cannot be sent is removed.
- The packets follow `ircDDBGateway` and `xlxd`.
  [REFERENCES](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/REFERENCES.md)
  names the revisions and lines.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
