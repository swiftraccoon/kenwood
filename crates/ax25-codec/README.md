# ax25-codec

Reads and writes AX.25 frames, the packets of amateur packet radio and APRS, as
bytes and as text. `no_std` with `alloc`; no I/O and no clock.

## Quick start

Read a packet that a modem received, and print it:

```rust
use ax25_codec::Ax25Packet;

let bytes = b"\x82\xa0\xa4\xa6\x40\x40\xe0\x9c\x60\x86\x82\x98\x98\x6f\x03\xf0hello";
let packet = Ax25Packet::from_bytes(bytes)?;
assert_eq!(packet.header.source, "N0CALL-7".parse()?);
assert_eq!(packet.information(), b"hello");
assert_eq!(packet.to_string(), "N0CALL-7>APRS:hello");
# Ok::<(), ax25_codec::Ax25Error>(())
```

Make a packet to send:

```rust
use ax25_codec::{Ax25Header, Ax25Packet, CommandResponse};

let header = Ax25Header {
    source: "N0CALL-7".parse()?,
    destination: "APRS".parse()?,
    digipeaters: "WIDE1-1,WIDE2-1".parse()?,
    command_response: CommandResponse::Command,
};
let bytes = Ax25Packet::ui(header, b"hello".to_vec()).to_bytes();
assert_eq!(bytes.len(), 35);
# Ok::<(), Box<dyn std::error::Error>>(())
```

[`kiss-tnc`](https://github.com/swiftraccoon/kenwood/tree/main/crates/kiss-tnc)
takes the bytes to and from a modem.
[`aprs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs) reads
and makes the information of APRS packets.

## What to use

| To | Use |
|---|---|
| read or write the bytes of a frame | `Ax25Packet::from_bytes`, `to_bytes` |
| make the frame of an APRS packet | `Ax25Packet::ui` |
| make any other frame | `Ax25Packet::new` |
| read or write a packet as text | `Ax25Packet::from_text`, `to_text` |
| show a packet to a person | `Display` of `Ax25Packet` |
| divide the text of a packet from APRS-IS | `PacketText` |
| compute the checksum of a frame | `frame_check_sequence` |

## Packets as text

Packet monitors, APRS-IS and some radios write a packet as text. An asterisk
marks the last digipeater that has repeated it. This crate reads that and marks
each of them:

```rust
use ax25_codec::Ax25Packet;

let packet = Ax25Packet::from_text(b"N0CALL-7>APRS,W1AW-1,WIDE1*,WIDE2-1:on\r")?;
let used = packet.header.digipeaters.iter().filter(|entry| entry.has_repeated);
assert_eq!(used.count(), 2);
assert_eq!(packet.to_string(), "N0CALL-7>APRS,W1AW-1*,WIDE1*,WIDE2-1:on<0x0d>");
# Ok::<(), ax25_codec::PacketTextError>(())
```

`Display` shows a byte that is not printable as `<0x0d>`, so a received packet
cannot control a terminal. `to_text` writes the bytes as they are.

Names such as `N0CALL-TS` or `qAC` on APRS-IS are not AX.25 addresses.
`PacketText` divides such a line and leaves its names to you.

## Addresses and paths

```rust
use ax25_codec::{Ax25Address, DigipeaterPath};

let station: Ax25Address = "N0CALL-7".parse()?;
assert_eq!(station.callsign, "N0CALL");
assert_eq!(station.ssid, 7);

let path: DigipeaterPath = "WIDE1-1,WIDE2-1".parse()?;
assert_eq!(path.len(), 2);
# Ok::<(), Box<dyn std::error::Error>>(())
```

- A callsign has one to six letters and digits, an SSID is 0 to 15, and a path
  has at most eight digipeaters.
- Text has uppercase letters and no SSID 0: `n0call`, `N0CALL-0` and `N0CALL-07`
  are errors. `Ax25Address::new("n0call", 7)` accepts lowercase letters.

## Limits

- A frame here is what a KISS modem gives: no flags, no bit stuffing and no
  checksum.
- Control fields have one byte (modulo 8). The two bytes of modulo 128 are not
  supported.
- The crate names the frames of connected mode and does not run a connection.
- `Ax25Packet::from_bytes` takes information of any length. Limit the length of
  input that you do not trust.
- The API is experimental and changes without notice.

The format is that of the
[AX.25 v2.2 specification](https://www.ax25.net/AX25.2.2-Jul%2098-2.pdf) of
July 1998.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
