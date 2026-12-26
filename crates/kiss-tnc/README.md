# kiss-tnc

Writes and reads KISS frames, the format between a computer and the modem of a
packet radio (TNC). `no_std` with `alloc`; no I/O and no clock.

## Quick start

Send a packet to the modem:

```rust
use kiss_tnc::KissFrame;

let packet = vec![0x9C, 0x60, 0xC0]; // an AX.25 frame without its checksum
let wire = KissFrame::data(packet).to_bytes();
assert_eq!(wire, [0xC0, 0x00, 0x9C, 0x60, 0xDB, 0xDC, 0xC0]);
```

Take the packets out of what the modem sends, in pieces of any size:

```rust
use kiss_tnc::{KissCommand, KissDecoder};

let mut decoder = KissDecoder::new();
let mut packets = Vec::new();
for bytes in [&[0xC0, 0x00, 0x9C, 0xDB][..], &[0xDC, 0xC0]] {
    decoder.push(bytes);
    loop {
        match decoder.next_frame() {
            Ok(Some(frame)) if frame.command == KissCommand::Data => {
                packets.push(frame.data);
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(error) => eprintln!("{error}"), // the next frame is not affected
        }
    }
}
assert_eq!(packets, [[0x9C, 0xC0]]);
```

[`ax25-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/ax25-codec)
reads the packets.

## Set the modem

A frame with another `KissCommand` and one byte of data sets a value, here the
time between keying the transmitter and the data:

```rust
use kiss_tnc::{KissCommand, KissFrame, KissPort};

let key_up = KissFrame {
    port: KissPort::ZERO,
    command: KissCommand::TxDelay,
    data: vec![30], // 300 ms
};
assert_eq!(key_up.to_bytes(), [0xC0, 0x01, 30, 0xC0]);
```

`KissFrame::return_command` ends KISS mode.

## Limits

- A new `KissDecoder` takes every packet of up to 1,024 bytes.
  `KissDecoder::with_max_frame_len` sets another limit.
- A frame with a wrong escape sequence is an error, and all of it is dropped.
  The [specification](https://www.ka9q.net/papers/kiss.html) drops nothing and
  goes on with the frame.
- One delimiter can end a frame and begin the next. If a modem also sends other
  text between its frames, use `KissDecoder::with_separate_delimiters`.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
