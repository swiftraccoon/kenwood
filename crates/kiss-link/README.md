# kiss-link

Sends and receives AX.25 packets through a modem in KISS mode (a TNC), over any
connection of [`kenwood-transport`]. Every call can be dropped at any time, so
it fits into a `tokio::select!` loop. For Tokio programs.

[`kenwood-transport`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/kenwood-transport

## Start

This program sends one packet and prints those that come in. The modem is at a
serial port and in KISS mode already. **It transmits what you send**: use your
own callsign.

```rust,no_run
use std::num::NonZeroU32;

use ax25_codec::Ax25Packet;
use kenwood_transport::SerialTransport;
use kenwood_transport::serial::{CloseMode, FlowControl, LineState, SerialOptions};
use kiss_link::{KissLink, Received};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = SerialTransport::open("/dev/ttyACM0", SerialOptions {
        baud: NonZeroU32::new(9_600).ok_or("no baud rate")?,
        flow_control: FlowControl::Hardware,
        dtr: LineState::Assert,
        rts: LineState::Assert,
        close_mode: CloseMode::Shutdown,
    })?;
    let mut link = KissLink::new(port);

    let hello = Ax25Packet::from_text(b"N0CALL>APZ001:>Hello")?;
    link.send_packet(&hello).await?;
    loop {
        match link.receive().await? {
            Received::Packet(packet) => println!("{packet}"),
            Received::NoPacket(other) => eprintln!("{other}"),
        }
    }
}
```

`receive` returns an error only when the connection fails. A frame that is
damaged or no packet is a value, and the next call goes on behind it.

For a TH-D75 or a TM-D750, begin with `enter_kiss` of [`kenwood-thd75`] or
[`kenwood-tmd750`]. It switches the radio to KISS mode and returns a session
with the methods that this page shows.

[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750

## Send while you wait for packets

`receive` also sends what waits in the queue. Put packets there with
`queue_packet`, which never waits:

```rust
use ax25_codec::Ax25Packet;
use kenwood_transport::Transport;
use kiss_link::{KissLink, KissLinkError};
use tokio::sync::mpsc::Receiver;

async fn talk<T: Transport>(
    link: &mut KissLink<T>,
    outgoing: &mut Receiver<Ax25Packet>,
) -> Result<(), KissLinkError> {
    loop {
        tokio::select! {
            received = link.receive() => println!("{:?}", received?),
            Some(packet) = outgoing.recv() => link.queue_packet(&packet)?,
        }
    }
}
```

`select!` drops the call that loses, here often in the middle of a packet. The
link keeps the rest of it, and the next call sends that first. The modem gets
every frame whole, once and in order, and no received byte is lost.

So a packet that was given to `send_packet` or `queue_packet` is on its way.
Do not send it again because a call was dropped. To know that the connection has
taken all packets of the queue, wait for `flush`.

## Set the modem

```rust
use kiss_link::{KissSettings, TxDelay};

let settings = KissSettings {
    tx_delay: Some(TxDelay::from_milliseconds(300)?),
    ..KissSettings::default()
};
// link.configure(&settings).await?;
# Ok::<(), kiss_link::KissTimeError>(())
```

`KissSettings` also has the persistence, the slot time, the tail, half or full
duplex, and the data rate. A field that is `None` leaves the modem as it is.

## End

`end` sends the frame that ends KISS mode, and `into_transport` gives the
connection back:

```rust
use kenwood_transport::Transport;
use kiss_link::{KissLink, KissLinkError};

async fn leave<T: Transport>(mut link: KissLink<T>) -> Result<T, KissLinkError> {
    link.end().await?;
    Ok(link.into_transport())
}
```

After an error the link is of no use any more. `into_transport` then gives the
connection back for `reopen` or `close`.

## Packets without KISS

A program that takes any `PacketPort` works with this link, with a radio in KISS
mode, and with a modem of your own for which you implement the trait.

## Limits

- `receive` makes packets of the data frames of port 0. Frames of the other
  ports come as they are.
- KISS has no answers. A packet that was sent is one that the connection has
  taken; nobody knows whether the modem transmitted it.
- A connection that does not take a frame within 10 seconds has failed.
- A frame from the modem can have 64 KiB.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
