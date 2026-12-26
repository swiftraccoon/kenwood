# dstar-gateway-server

A D-STAR reflector: stations link to one of its modules and hear each other. It
takes links by `DExtra`, `DPlus` and `DCS`. The program `polaris` is a reflector
for tests; with the library, which runs on tokio, a program builds its own.

## Start a reflector

```bash
cargo run -p dstar-gateway-server --bin polaris
```

It takes `DExtra` links on UDP port 30001, also from the network, and lets
everybody talk. Link to its module A from another terminal:

```bash
cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
```

This prints `linked to XRF000 A at 127.0.0.1:30001`, and then for one minute
what happens there. Ctrl-C ends the reflector. These variables change it:

| Variable | Without it | Sets |
|---|---|---|
| `POLARIS_BIND` | `0.0.0.0:30001` | address and UDP port; `127.0.0.1:30001` takes links from this computer only |
| `POLARIS_CALLSIGN` | `POLARIS` | its callsign, up to seven characters |
| `POLARIS_MODULES` | `ABCD` | its modules, one letter for each |
| `RUST_LOG` | `debug` for the reflector, `info` for the rest | what goes to the log, on stderr |

The exit code is 0 after Ctrl-C and 1 after a failure, such as a wrong setting.

## In a program of your own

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
- `DExtra` and `DCS` stations choose the module. `DPlus` stations cannot; they
  get the first one.
- A station has to unlink before it changes its module or its callsign.

## Log

A `Reflector` logs refusals, removed stations and failures with `tracing`. The
example `json_log` writes them as JSON.

A program that needs every link and every transmission, or has its packets from
elsewhere, uses a `ProtocolEndpoint` for each protocol: it takes a datagram and
returns the answers, the events and who gets the voice.

## Limits

Each of these is a setting of `ReflectorConfig`:

| Limit | Default |
|---|---|
| stations for each protocol | 250 |
| stations on a module, for each protocol | 50 |
| voice packets per second to a station | 60; a transmission has 50 |
| silence after which a station is removed | 30 s |
| silence after which a transmission is over | 2 s |

- A station to which five packets in a row cannot be sent is removed.
- The packets follow `ircDDBGateway` and `xlxd`.
  [REFERENCES](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/REFERENCES.md)
  names the revisions and lines.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
