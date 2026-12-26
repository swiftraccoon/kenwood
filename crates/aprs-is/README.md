# aprs-is

Connects to APRS-IS, the servers that pass APRS packets over the internet.
Receives packets with a filter, and sends your own packets or those that your
radio hears. For Tokio programs.

## Quick start

See what the network has about a station, here `W1AW`:

```bash
cargo run -p aprs-is --example monitor -- W1AW
```

The program only receives. It prints the packets of the station, those that it
has repeated and the messages to it, until you press Ctrl+C.

A program of your own that prints the positions within 100 km of a place:

```rust,no_run
use aprs_is::{AprsIsClient, AprsIsConfig, AprsIsEvent};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = AprsIsConfig::receive_only("N0CALL")? // your callsign
        .with_raw_filter("r/35.25/-97.75/100")?;
    let mut client = AprsIsClient::connect(config).await?;
    loop {
        match client.next_event().await? {
            AprsIsEvent::Packet(packet) => println!("{}", packet.line()),
            AprsIsEvent::Disconnected => return Ok(()),
            event => println!("{event:?}"),
        }
    }
}
```

## Choose what to receive

A filter is one or more clauses with spaces between them. The server sends the
packets that one of them asks for, and the messages for your station.

| Clause | Packets |
| --- | --- |
| `r/35.25/-97.75/100` | with a position within 100 km of a place |
| `b/W1AW*` | from stations whose name begins with `W1AW` |
| `g/W1AW*` | with a message to them |
| `d/W1AW-1` | that this digipeater has repeated |
| `-b/N0CALL-7` | with `-`: these are left out |

The [server's documentation](https://www.aprs-is.net/javAPRSFilter.aspx) has all
clauses. `AprsIsFilter` makes them from values, and checks them.

## Read a packet

`packet.raw()` gives the bytes of a received packet:

```rust
use aprs_is::AprsIsLine;

let line = AprsIsLine::parse(b"W1AW-3>APZ001,TCPIP*,qAC,T2TEST:>On the internet")?;
assert_eq!(line.source().as_str(), "W1AW-3");
assert_eq!(line.information(), b">On the internet");
# Ok::<(), aprs_is::AprsIsLineError>(())
```

[`aprs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs) reads
the position, message or weather in the information.

## Send a packet

What you send goes to every user of the network, to map sites, and by gateways
to the radio. Use only your own callsign, and send no test packets.

`AprsIsConfig::new` logs in to send. It computes the passcode of your callsign.
Wait until the server has verified it; before that, a packet is an error.

```rust,no_run
use aprs_is::{AprsIsClient, AprsIsConfig, AprsIsEvent};
use ax25_codec::Ax25Packet;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let mut client = AprsIsClient::connect(AprsIsConfig::new("N0CALL")?).await?;
loop {
    match client.next_event().await? {
        AprsIsEvent::LoggedIn { .. } => break,
        AprsIsEvent::LoginRejected { reason } => return Err(reason.into()),
        AprsIsEvent::Disconnected => return Err("the server closed the connection".into()),
        AprsIsEvent::Packet(_) | AprsIsEvent::Comment(_) => {}
    }
}
let packet = Ax25Packet::from_text(b"N0CALL>APZ001,TCPIP*:>On the internet")?;
client.send_packet(&packet).await?;
client.shutdown().await?;
# Ok(())
# }
```

`TCPIP*` in the path marks a packet that comes from a program and not from the
radio. `APZ001` names your program; `APZ` is free for experiments.

## Pass packets on from the radio

A program that does this is a gateway, or `IGate`. It needs a verified login
too.

```rust
use aprs_is::{AprsIsUplinkLine, IGateMessaging};
use ax25_codec::Ax25Packet;

let heard = Ax25Packet::from_text(b"W1AW-3>APZ001,WIDE1-1*:>On the radio")?;
let gateway = "N0CALL-10".parse()?;
let line = AprsIsUplinkLine::gated_from_rf(&heard, &gateway, IGateMessaging::ReceiveOnly)?;
assert_eq!(
    line.as_bytes(),
    b"W1AW-3>APZ001,WIDE1-1*,qAO,N0CALL-10:>On the radio\r\n"
);
// client.send_uplink_line(&line).await?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

A packet that must not go there is an error with the reason, for example one
with `NOGATE` in its path or a query to all stations. If another gateway has
transmitted a packet inside one of its own, only the packet inside goes on.

For the other direction, `AprsIsLine::blocks_gating_to_rf` says which packets
must not be transmitted.

## Stay connected

- Call `maybe_send_keepalive` in the loop that waits for events. It sends a
  comment when nothing was sent for two minutes.
- After `AprsIsEvent::Disconnected`, `reconnect` connects and logs in again.
- `AprsIsClient::connect_with_retry` tries again until a server answers.
- `next_event` waits until something comes. It can be cancelled without losing
  anything. After a cancelled or failed send, nothing can be sent until
  `reconnect`.

## Limits

- The connection is not encrypted.
- A line to a server has at most 512 bytes and one from a server at most 1,024,
  with the line end.
- To connect, to send a line and to close take at most ten seconds each.
- The rules of the network are at <https://www.aprs-is.net/>.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
