# aprs-station

An APRS station for your program: it receives packets, exchanges messages with
acknowledgements, sends your position, works as a digipeater, and passes packets
between the radio and the Internet. For Tokio programs, with any modem in KISS
mode.

## Start

This program prints what the radio hears, and transmits nothing. The modem is at
a serial port and in KISS mode already.

```rust,no_run
use std::num::NonZeroU32;

use aprs_station::{AprsStation, StationConfig, StationEvent};
use kenwood_transport::SerialTransport;
use kenwood_transport::serial::{CloseMode, FlowControl, LineState, SerialOptions};
use kiss_link::KissLink;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = SerialTransport::open("/dev/ttyACM0", SerialOptions {
        baud: NonZeroU32::new(9_600).ok_or("no baud rate")?,
        flow_control: FlowControl::Hardware,
        dtr: LineState::Assert,
        rts: LineState::Assert,
        close_mode: CloseMode::Shutdown,
    })?;
    let mut station = AprsStation::new(KissLink::new(port), StationConfig::default());
    loop {
        match station.next_event().await? {
            StationEvent::PacketReceived { packet, .. } => println!("{packet}"),
            StationEvent::NoPacket(other) => eprintln!("{other}"),
            _ => {}
        }
    }
}
```

`next_event` waits until there is something to report. An error means that the
connection has failed. A damaged frame or a packet that nobody can read is an
event, and the station goes on.

With a TH-D75 or a TM-D750, give `AprsStation::new` the session that
`enter_kiss` of [`kenwood-thd75`] or [`kenwood-tmd750`] returns.

[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750

## Exchange messages

**From here on, the station transmits.** Give it your callsign and the name of
your program, its tocall. Names with `APZ` are free for experiments.

```rust
use aprs_station::{AprsStation, StationConfig, StationEvent};
use kiss_link::PacketPort;

async fn chat<P: PacketPort>(port: P) -> Result<(), Box<dyn std::error::Error>> {
    let config = StationConfig::new("N0CALL-9".parse()?, "APZ001".parse()?);
    let mut station = AprsStation::new(port, config);
    let hello = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    loop {
        match station.next_event().await? {
            StationEvent::MessageReceived { from, message } => {
                println!("{from}: {}", message.text());
            }
            StationEvent::MessageDelivered(id) if id == hello => println!("delivered"),
            StationEvent::MessageGivenUp(id) if id == hello => println!("no answer"),
            _ => {}
        }
    }
}
```

The station sends a message up to five times, 30 seconds apart, until it is
acknowledged. It acknowledges the messages that it gets, and reports each once,
however many copies come. This also works with stations on the Internet if a
gateway is near.

## Show the stations

`station.stations()` has the last position, status and weather of every station
that was heard within an hour, the last one first:

```rust
use aprs_station::AprsStation;
use kiss_link::PacketPort;

fn show<P: PacketPort>(station: &AprsStation<P>) {
    for entry in station.stations().recent() {
        if let Some(position) = entry.position() {
            println!("{} is at {position}", entry.address());
        }
    }
}
```

`StationEvent::PacketReceived` has each packet with all that it says.

## Send your position

```rust
use aprs::{AprsFrameHeader, Speed, standard_path};
use aprs_station::AprsStation;
use kiss_link::PacketPort;
use nmea_codec::Position;

fn report<P: PacketPort>(
    station: &mut AprsStation<P>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Once:
    let position = Position::new(35.25, -97.75)?;
    station.queue_position(position)?;

    // While you move: call this with every position of the GPS receiver.
    let _is_sent = station.update_motion(Speed::from_kmh(50.0)?, None, position)?;

    // Anything else that `aprs` can write:
    let me = AprsFrameHeader::new("N0CALL-9".parse()?, "APZ001".parse()?, standard_path());
    station.queue_packet(me.status(&"Listening".parse()?))?;
    Ok(())
}
```

These methods return at once. `next_event` sends what they have queued, and so
does `flush` for a program that ends then. `update_motion` sends a position when
the speed, a turn or the time asks for it, by the rules of `SmartBeaconing`.

With `query_position` in the configuration, the station also answers a message
`?APRSP`, the question for its position.

## Pass packets on by radio

A digipeater repeats packets for stations with a weak signal. This one answers
to `WIDE1-1`, as a station at home does for the mobile ones around it:

```rust
use aprs::{Digipeater, DigipeaterAliases};
use aprs_station::StationConfig;

let aliases = DigipeaterAliases {
    uidigipeat: vec!["WIDE1-1".parse()?],
    ..DigipeaterAliases::default()
};
let config = StationConfig {
    digipeater: Some(Digipeater::new("N0CALL-9".parse()?, aliases)),
    ..StationConfig::new("N0CALL-9".parse()?, "APZ001".parse()?)
};
# drop(config);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Pass packets between the radio and the Internet

`IGate` has the rules of a gateway. Give it every packet of both sides, and send
what it returns:

```rust
use std::time::{Duration, Instant};

use aprs::{AprsFrameHeader, standard_path};
use aprs_is::{AprsIsClient, AprsIsEvent};
use aprs_station::{AprsStation, IGate, IGateRules, StationEvent};
use kiss_link::PacketPort;

/// `network` is logged in.
async fn run_gateway<P: PacketPort>(
    station: &mut AprsStation<P>,
    network: &mut AprsIsClient,
) -> Result<(), Box<dyn std::error::Error>> {
    let header = AprsFrameHeader::new("N0CALL-10".parse()?, "APZ001".parse()?, standard_path());
    let mut gateway = IGate::new(header, IGateRules {
        max_digipeaters: 1,
        receiver_heard_within: Duration::from_mins(30),
        sender_not_heard_for: Duration::from_mins(10),
        receiver_not_online_for: Duration::from_mins(10),
    })?;
    loop {
        tokio::select! {
            event = station.next_event() => {
                if let StationEvent::PacketReceived { packet, .. } = event?
                    && let Ok(line) = gateway.pass_to_internet(&packet, Instant::now())
                {
                    network.send_uplink_line(&line).await?;
                }
            }
            event = network.next_event() => match event? {
                AprsIsEvent::Packet(packet) => {
                    if let Ok(packet) = gateway.pass_to_radio(&packet, Instant::now()) {
                        station.queue_packet(packet)?;
                    }
                }
                AprsIsEvent::Disconnected => return Err("the server has gone".into()),
                _ => {}
            },
        }
    }
}
```

Nearly everything goes from the radio to the Internet. The other way, only
messages to stations near the gateway go out, each followed by one position of
its sender. The errors say why a packet stays where it is.
[`aprs-is`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-is)
shows how to log in and stay connected.

`select!` drops the call that loses, here often `next_event` in the middle of a
packet. That is safe: no packet is lost, sent twice or cut off. A program can
wait for keys or a GPS receiver in the same way.

## Go on after a pause

`pause` gives the port back, for example to set the frequency of the radio or to
open a lost connection again. `resume` goes on with the same messages and
stations.

## Limits

- `next_event` has to run. While no call waits, the station does nothing, and
  the next call does what was due.
- KISS has no answers: a packet that was sent is one that the modem has taken.
  Nobody knows whether it was transmitted.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
