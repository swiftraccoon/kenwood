# dstar-gateway

Links a program to a D-STAR reflector: it logs in, receives and sends voice, and
ends the link. It speaks `DPlus`, `DExtra` and `DCS`, with tokio or without.

To use a reflector without writing a program, take
[`sextant`](https://github.com/swiftraccoon/kenwood/tree/main/crates/sextant),
which listens and talks in a window,
[`thd75-listen`](https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75-listen),
which plays a reflector on the command line, or
[`stargazer`](https://github.com/swiftraccoon/kenwood/tree/main/crates/stargazer),
which records.

## Quick start

Start the reflector for tests that belongs to this workspace. It needs neither
the internet nor a registered callsign:

```bash
cargo run -p polaris
```

Link to its module A in a second terminal. The example prints for one minute
what happens there:

```bash
cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
```

Talk to it from a third one. This sends 1.2 seconds of silence:

```bash
cargo run -p dstar-gateway --example send_voice -- W1AW XRF000 127.0.0.1:30001 A --transmit
```

For another reflector, give your callsign, its name, its address with the port,
and the module. The first letters of the name tell the protocol: `REF` is
`DPlus`, `XRF` and `XLX` are `DExtra`, `DCS` is DCS. A `REF` reflector takes
only callsigns that are registered with the `DPlus` login server.

## In a program of your own

```toml
[dependencies]
dstar-gateway = { git = "https://github.com/swiftraccoon/kenwood" }
dstar-gateway-core = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This one prints who talks:

```rust,no_run
use dstar_gateway::tokio_shell::{Connector, LinkTarget};
use dstar_gateway_core::{ClientProtocol, Event, Module};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target = LinkTarget {
        protocol: ClientProtocol::DExtra,
        endpoint: "127.0.0.1:30001".parse()?,
        callsign: "N0CALL".parse()?,
        local_module: Module::B,
        reflector_module: Module::A,
    };
    let mut link = Connector::new().connect(&target).await?;
    while let Some(event) = link.session.next_event().await {
        match event {
            Event::VoiceStart { header, .. } => {
                println!("{} calls {}", header.my_call, header.ur_call);
            }
            Event::Disconnected { reason } => println!("The link ended: {reason}."),
            _ => {}
        }
    }
    Ok(link.session.join().await?) // the error, if the socket failed
}
```

- `Connector` looks up the name, logs in for `DPlus`, and tries one address
  after the other, for 35 seconds at most.
- Keep calling `next_event`: while 256 events wait, the session receives nothing
  and sends no keepalives.
- `AsyncSession::disconnect` ends the link. Without it, the reflector keeps the
  link until it misses the keepalives.

## Send voice

Everybody who listens to the module hears it. Send only with your own callsign.

A transmission is a header, a frame every 20 ms, and an end:
`AsyncSession::send_header`, `send_voice` and `send_eot`. `LinkTarget::routing`
and `DstarHeader::for_relay` make the header. The example `send_voice` has the
whole way.

## Examples

Each file in
[`examples`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway/examples)
begins with its command line.

| Example | What it does |
|---|---|
| `connect` | prints for one minute what happens on a module |
| `send_voice` | sends 1.2 seconds of silence, with `--transmit` only |
| `dprs_positions` | prints the positions that stations send beside their voice |
| `reconnect` | links again after a failure, with growing waits |
| `bridge` | passes voice between two modules, with `--forward` only |
| `blocking` | prints events without a tokio runtime; needs `--features blocking` |
| `record_datagrams` | drives a session itself and writes the packets to a file |

## Features

| Feature | Adds |
|---|---|
| `blocking` | `blocking_shell`: a session for programs without a tokio runtime. The crate depends on tokio all the same. |
| `insecure-plaintext-xlx-directory` | a client for the list of the XLX registry. The list comes over plain HTTP, so anybody on the way can change it. |
| `hardware-tests` | tests with real reflectors, which `cargo test` ignores |

None is on by default.

## Limits

- Voice stays compressed.
  [`mbelib-rs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/mbelib-rs)
  decodes it.
- A send that succeeds does not mean that the reflector received the packet.
- The API is experimental and changes without notice.

## More

- [The book](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/book/src/SUMMARY.md)
  explains D-STAR and leads to a first program.
- [ARCHITECTURE](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/ARCHITECTURE.md)
  says how the three D-STAR crates share the work, and why.
- [REFERENCES](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/REFERENCES.md)
  names the public source of each rule of the protocols.
- [CHANGELOG](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/CHANGELOG.md)
  says what has changed for programs that use the crates.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
