# dmr-rewind

Receives DMR calls from a `BrandMeister` master server over the Internet. The
Tokio client logs in to the service Open DMR Terminal, asks for talkgroups,
keeps the session alive and returns every packet of a call. It never transmits.

Depend on this crate for the client, and on [`dmr-rewind-core`] for the packets
and their fields, which the events contain. [`pulsar`] is a finished recorder
that uses both.

[`dmr-rewind-core`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dmr-rewind-core
[`pulsar`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/pulsar

## What you need

1. A seven-digit DMR ID.
2. A **Hotspot Security** password for this ID. Set it in `SelfCare` on the
   website of `BrandMeister`. It is not the password of the website, an API key
   or the password of a repeater.
3. The address of a master server that offers Open DMR Terminal, usually on UDP
   port 54006. Its operator can restrict the service, the talkgroups, the number
   of connections and the use of recordings.

## Start

```toml
[dependencies]
dmr-rewind = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This program prints who calls talkgroup 91:

```rust,no_run
use dmr_rewind::{
    Client, ClientConfig, DestinationId, EventKind, SubscriberId, Subscription,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = "203.0.113.10:54006".parse()?; // the master server
    let dmr_id = SubscriberId::new(1_234_567)?; // your DMR ID
    let password = std::env::var("BM_HOTSPOT_PASSWORD")?;
    let config = ClientConfig::new(server, dmr_id, password)?
        .with_subscriptions(vec![Subscription::group(DestinationId::new(91)?)])?;

    let mut client = Client::connect(config).await?;
    loop {
        match client.next_event().await?.into_kind() {
            EventKind::VoiceHeader(start) => {
                let call = start.link_control();
                println!("{} calls {}", call.source_id, call.destination_id);
            }
            EventKind::Audio(voice) => {
                let _frames = voice.data(); // 60 ms of AMBE+2 in 27 bytes
            }
            EventKind::Close(_) => return Ok(()), // the server ended the session
            _ => {}
        }
    }
}
```

`Subscription::private` asks for the private calls to a DMR ID. The client takes
no host names; `tokio::net::lookup_host` finds the address of one.

## Other work between two packets

`next_event_for` waits for a limited time. A timeout around `next_event` could
end the session, because it can interrupt the client while it sends.

```rust,no_run
use std::time::Duration;

use dmr_rewind::{Client, Error, EventKind};

/// Returns whether the session goes on.
async fn poll(client: &mut Client) -> Result<bool, Error> {
    let wait = Duration::from_millis(250);
    let Some(event) = client.next_event_for(wait).await? else {
        return Ok(true); // nothing arrived
    };
    println!("packet {}", event.metadata().sequence());
    Ok(!matches!(event.kind(), EventKind::Close(_)))
}
```

## End a session and connect again

- `Client::close` tells the server that the session ends.
- When the server asks for the login again during a session, the client answers
  and asks for all talkgroups again. It returns the calls that arrive meanwhile
  afterwards.
- After an error the client does not connect again by itself. Drop it, look up
  the address again and call `Client::connect`, with a longer wait after each
  failure.

## Read saved datagrams

An event has the datagram that it was made of, `metadata().raw_datagram()`. A
saved one becomes an event again:

```rust
use std::time::SystemTime;

use dmr_rewind::{Event, EventKind};

let datagram = b"REWIND01\x12\x09\x01\0\x05\0\0\0\0\0".to_vec();
let event = Event::from_datagram(datagram, SystemTime::UNIX_EPOCH)?;
assert!(matches!(event.kind(), EventKind::Terminator(_)));
assert_eq!(event.metadata().sequence().get(), 5);
# Ok::<(), dmr_rewind_core::CodecError>(())
```

## Limits

- One connection carries one call at a time. With several subscriptions a call
  hides another one that overlaps it. Use more connections only if the operator
  of the server allows it.
- REWIND is UDP without encryption. The password itself is not sent, but
  everybody on the way can read the voice and the DMR IDs, and nothing protects
  the packets against changes. Where this matters, use a network that you trust,
  or a VPN if the server has one.
- The crate has no decoder for AMBE+2.
- The service Simple External Application, UDP port 54005, has another login and
  is not supported.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
