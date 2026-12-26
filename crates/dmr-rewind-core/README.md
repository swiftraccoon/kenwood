# dmr-rewind-core

Reads and writes the datagrams of REWIND, the UDP protocol with which a
`BrandMeister` master server passes DMR calls to a program. No I/O, no clock and
no session.

Depend on this crate for the packets and their fields, and on [`dmr-rewind`] for
a client that logs in and receives calls.

[`dmr-rewind`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dmr-rewind

## Start

Read a datagram, here the one that names the two sides of a call:

```rust
use dmr_rewind_core::{Packet, Payload};

let datagram = b"REWIND01\x28\x09\x01\x00\x2a\x00\x00\x00\x20\x00\
    \x07\x00\x00\x00\x32\x52\x2f\x00\x5b\x00\x00\x00\
    W1AW\0\0\0\0\0\0WORLD\0\0\0\0\0";

let packet = Packet::from_bytes(datagram)?;
match packet.payload() {
    Payload::SuperHeader(call) => {
        assert_eq!(call.source_call.to_trimmed_lossy(), "W1AW");
        assert_eq!(call.source_id.get(), 3_101_234);
        assert_eq!(call.target_id.get(), 91);
    }
    other => println!("{other:?}"),
}
# Ok::<(), dmr_rewind_core::CodecError>(())
```

Write one, here the request for the calls of a talkgroup:

```rust
use dmr_rewind_core::{
    Packet, PacketFlags, PacketType, Payload, SessionType, Subscription,
};

let packet = Packet::new(
    PacketType::Subscription,
    PacketFlags::NONE,
    7.into(), // the sequence number
    Payload::Subscription(Some(Subscription {
        session_type: SessionType::GroupVoice,
        target: 91.into(),
    })),
)?;
let datagram = packet.to_bytes();
assert_eq!(datagram.len(), 26);
# Ok::<(), dmr_rewind_core::CodecError>(())
```

## The packets of a call

| `Payload` | Content |
| --- | --- |
| `SuperHeader` | group or private call, DMR IDs and call signs of both sides |
| `DmrVoiceHeader` | full link control: group or private call and both DMR IDs |
| `DmrAudio` | 60 ms of voice as three AMBE+2 frames of 9 bytes |
| `DmrEmbeddedData` | the data between the voice frames, as bytes |
| `DmrTerminator` | end of the voice, with or without full link control |

The workspace has no decoder for the voice: `mbelib-rs` decodes the AMBE of
D-STAR, which is another format.

## Log in

A client names itself with a keepalive, the server answers with a challenge, and
the client replies with a digest of the challenge and its password:

```rust
use dmr_rewind_core::{
    Packet, PacketFlags, PacketType, Payload, ServiceCode, VersionData,
    authentication_digest,
};

let hello = Packet::new(
    PacketType::KeepAlive,
    PacketFlags::NONE,
    0.into(),
    Payload::KeepAlive(Some(VersionData {
        remote_id: 3_101_234.into(), // the DMR ID of the user
        service: ServiceCode::OPEN_TERMINAL,
        description: b"my-program/1.0".to_vec(),
    })),
)?;
assert_eq!(hello.header().payload_len, 19);

let challenge = [0x12, 0x34, 0x56, 0x78]; // from a `Payload::Challenge`
let reply = Packet::new(
    PacketType::Authentication,
    PacketFlags::NONE,
    1.into(),
    Payload::Authentication(authentication_digest(&challenge, b"example")),
)?;
assert_eq!(reply.header().payload_len, 32);
# Ok::<(), dmr_rewind_core::CodecError>(())
```

An empty keepalive from the server ends the login. [`dmr-rewind`] does all of
this, and its README says where the password comes from.

## Limits

- The crate is made for one service, Open DMR Terminal: service `0x21` on UDP
  port 54006, with a seven-digit DMR ID and its Hotspot Security password. The
  service Simple External Application (UDP port 54005, with credentials from an
  administrator) is not implemented.
- A packet type without a content of its own in `Payload` keeps its bytes as
  `Payload::Opaque`; a code without a name keeps its number.
- The API is experimental and changes without notice.

## Sources

The structure of the packets follows [`go-brandmeister`] of `BrandMeister` (MIT
license). The constants and the behavior of Open DMR Terminal were compared with
[`Rewind.h`] of `DigestPlay` and with [`pyspot_rx.py`] of DJ4CK, both GPL-3.0;
no code of the two is in this crate.

[`go-brandmeister`]: https://github.com/BrandMeister/go-brandmeister/tree/master/rewind
[`Rewind.h`]: https://github.com/BrandMeister/DigestPlay/blob/master/Rewind.h
[`pyspot_rx.py`]: https://github.com/abo4/pyspot_rx/blob/main/pyspot_rx.py

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
