# dstar-gateway-core

Reads and writes the packets between stations and D-STAR reflectors, and follows
the state of a link. It knows the protocols `DPlus`, `DExtra` and `DCS`. No I/O
and no clock.

A program that links to a reflector starts with
[`dstar-gateway`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway),
which adds the sockets and the clock.

## Quick start

Write the first packet of a transmission, and read it as the reflector does:

```rust
use dstar_gateway_core::codec::{Packet, StreamEncoder, VoicePacket};
use dstar_gateway_core::{DstarHeader, HeaderFlags, NullSink, ProtocolKind, StreamId, Suffix};

let stream = StreamEncoder {
    protocol: ProtocolKind::DExtra,
    stream_id: StreamId::new(0x1234).ok_or("no stream has the number 0")?,
    header: DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: "XRF000 A".parse()?, // module A of the reflector
        rpt1: "N0CALL B".parse()?, // module B of the station
        ur_call: "CQCQCQ".parse()?,
        my_call: "N0CALL".parse()?,
        my_suffix: Suffix::EMPTY,
    },
};
let datagram = stream.encode_header().ok_or("DCS has no packet for a header")?;

let packet = Packet::decode(ProtocolKind::DExtra, &datagram, &mut NullSink)?;
let Packet::Voice(VoicePacket::Header { header, .. }) = packet else {
    return Err("another packet".into());
};
assert_eq!(header.my_call.to_string(), "N0CALL");
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What to use

| To | Use |
|---|---|
| read a packet of any protocol | `codec::Packet::decode` |
| write the packets of a transmission | `codec::StreamEncoder` |
| link to a reflector | `Session`, or `SessionCore` with checks at run time |
| serve a station as a reflector | `ServerSessionCore` |
| read text and positions beside the voice | `SlowDataCollector` |
| send them | `SlowDataTextMessage`, `GpsLine` |
| find lost and late frames | `FrameOrder` |
| know what a station asks its gateway for: link, unlink, echo | `UrCallAction` |
| read and merge lists of reflectors | `hosts` |
| record a transmission and send it back | `echo::EchoUnit` |

Each has an example in its documentation.

## Link with a loop of your own

A session takes the time and the datagrams that arrive, and returns the ones to
send. `Driver` describes the loop. Here the example answers for the reflector:

```rust
use dstar_gateway_core::{Configured, DExtra, Driver, Event, Module, Session};

let reflector = "127.0.0.1:30001".parse()?;
let now = std::time::Instant::now();
let mut connecting = Session::<DExtra, Configured>::builder()
    .callsign("N0CALL".parse()?)
    .local_module(Module::B)
    .reflector_module(Module::A)
    .peer(reflector)
    .build()
    .connect(now)?;
let request = connecting.poll_transmit().ok_or("no request")?;
assert_eq!(request.payload, b"N0CALL  BA\0");

connecting.handle_input(now, reflector, b"N0CALL  BAACK\0")?;
assert!(matches!(connecting.poll_event(), Some(Event::Connected { .. })));
let connected = connecting.promote()?; // it can send voice and end the link
assert!(connected.poll_timeout().is_some()); // when the next keepalive is due
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Read text and positions

Each frame has three bytes beside its voice, the slow data. A collector puts
them together, one for each transmission:

```rust
use dstar_gateway_core::{FrameSequence, SlowData, SlowDataCollector, VoiceFrame};

fn print_slow_data(collector: &mut SlowDataCollector, number: FrameSequence, frame: &VoiceFrame) {
    for received in collector.push(number, frame.slow_data) {
        match received {
            Ok(SlowData::Text(message)) => println!("{message}"),
            Ok(SlowData::Gps(line)) => println!("{line}"),
            Ok(_) => {}
            Err(error) => eprintln!("{error}"),
        }
    }
}
```

A GPS line is an NMEA sentence, which
[`nmea-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec)
reads, or an APRS packet (D-PRS), which `dprs::DprsPacket` of
[`aprs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs) reads.

## Limits

- Voice stays compressed.
  [`mbelib-rs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/mbelib-rs)
  decodes it.
- `DPlus` needs a login over TCP, which `dstar-gateway` does. This crate reads
  the answer of the server.
- Calls that ircDDB routes to a callsign (G2) are not part of it.
- The packets are those of `ircDDBGateway` and `xlxd`.
  [REFERENCES](https://github.com/swiftraccoon/kenwood/blob/main/crates/dstar-gateway/REFERENCES.md)
  names the revisions and lines.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
