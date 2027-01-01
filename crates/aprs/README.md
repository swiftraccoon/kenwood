# aprs

Reads and makes APRS packets: positions, messages, objects, weather, telemetry
and status. It also sends messages again until they are acknowledged, repeats
packets as a digipeater, and lists the stations that were heard. No I/O and no
clock.

## Quick start

Read a received packet:

```rust
use aprs::AprsData;
use ax25_codec::Ax25Packet;

let packet = Ax25Packet::from_text(b"N0CALL-7>APZ001,WIDE1-1:!4903.50N/07201.75W>Mobile")?;
let destination = packet.header.destination.callsign.as_str();
let text = match AprsData::from_bytes_with_destination(packet.information(), destination)? {
    AprsData::Position(report) => format!("at {}: {}", report.position(), report.comment()),
    AprsData::Message(message) => format!("to {}: {}", message.addressee(), message.text()),
    other => format!("{other:?}"),
};
assert_eq!(text, "at 49.058333, -72.029167: Mobile");
# Ok::<(), Box<dyn std::error::Error>>(())
```

The destination is needed because a Mic-E packet has its latitude there.

Make a packet with a position:

```rust
use aprs::{AprsFrameHeader, AprsSymbol, PositionReport, standard_path};
use nmea_codec::Position;

let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, standard_path());
let packet = header.position_report(&PositionReport {
    position: Position::new(49.058333, -72.029167)?,
    symbol: AprsSymbol::CAR,
    comment: "Mobile".parse()?,
});
assert_eq!(
    packet.to_string(),
    "N0CALL-7>APZ001,WIDE1-1,WIDE2-1:!4903.50N/07201.75W>Mobile"
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`N0CALL-7` stands for your callsign, and `APZ001` names your program. `APZ` is
free for experiments.

A packet is an `Ax25Packet` of
[`ax25-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/ax25-codec).
[`kiss-tnc`](https://github.com/swiftraccoon/kenwood/tree/main/crates/kiss-tnc)
takes its bytes to and from a radio, and
[`aprs-is`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-is)
receives packets from the internet. A `Position` is that of
[`nmea-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec),
which reads it from a GPS receiver.

## Messages

`AprsMessenger` sends a message until the other station acknowledges it, and
finds the messages that came before. The program transmits the packets and
passes the time:

```rust
use aprs::{AprsData, AprsFrameHeader, AprsMessenger, DirectMessageAddressee, standard_path};
use ax25_codec::{Ax25Address, Ax25Packet};
use std::time::Instant;

let station: Ax25Address = "N0CALL-7".parse()?;
let header = AprsFrameHeader::new(station.clone(), "APZ001".parse()?, standard_path());
let mut messenger = AprsMessenger::new(header);
messenger.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;

// At once, and whenever `messenger.next_due` says so:
if let Some((id, packet)) = messenger.packet_to_send(Instant::now()) {
    assert_eq!(packet.information(), b":W1AW-3   :Hello{1");
    // Transmit `packet`, then:
    messenger.commit_send(&id, Instant::now())?;
}

// With each received packet:
let packet = Ax25Packet::from_text(b"W1AW-3>APZ001::N0CALL-7 :Hi{21")?;
if let AprsData::Message(message) = AprsData::from_bytes(packet.information())?
    && message.is_to(&station)
{
    let sender = DirectMessageAddressee::try_from(&packet.header.source)?;
    messenger.process_incoming(&sender, &message);
    if let Some(id) = message.message_id() {
        let answer = messenger.build_ack(&sender, id);
        assert_eq!(answer.information(), b":W1AW-3   :ack21");
        // Transmit `answer`.
    }
    if messenger.is_new_incoming(&sender, &message, Instant::now()) {
        assert_eq!(message.text(), "Hi");
        // Show the message.
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

- A message goes out at once and then every 30 seconds, five times at most.
  `MessengerConfig` changes that. `cleanup_expired` returns the messages that
  nobody acknowledged.
- Acknowledge every copy of a message, because the sender may have missed the
  first answer. Show only the first copy.
- `{` begins the ID of a message, so the text cannot have it. In a bulletin it
  is text.

## What to use

Each of these has an example in its documentation.

| To | Use |
|---|---|
| send the position of a moving station in few bytes | `MiceReport`, `AprsFrameHeader::position_compressed` |
| send it when it is worth it, depending on speed and turns | `SmartBeaconing` |
| place something else on the map | `ObjectReport`, `ItemReport` |
| send a status or a bulletin | `AprsFrameHeader::status`, `bulletin` |
| know on which frequency to call a station, or announce your own | `frequency::FrequencyInfo` |
| send weather | `AprsWeather`, `WeatherReport` |
| send telemetry | `TelemetryReport` |
| know what received telemetry means | `TelemetryDefinition` |
| ask other stations for a report, or answer them | `AprsQuery` |
| read or write the position of a D-STAR radio (D-PRS) | `dprs::DprsPacket` |
| repeat packets for others | `Digipeater` |
| list the stations that were heard, and those near a place | `StationList` |

## Limits

- The formats are those of [APRS 1.0.1](https://www.aprs.org/doc/APRS101.PDF),
  with these of [later proposals](https://www.aprs.org/aprs12.html):
  acknowledgements in replies, analog telemetry up to 999 (any number if it is
  received), [frequencies](https://www.aprs.org/info/freqspec.txt), and the
  added digits of [`!DAO!`](https://www.aprs.org/datum.txt), which are read and
  not written.
- Texts to send are ASCII, those of messages at most 67 bytes. Received texts
  are UTF-8 of any length.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
